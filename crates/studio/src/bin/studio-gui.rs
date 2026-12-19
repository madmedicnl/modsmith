use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Mutex;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use clap::Parser;
use glam::{Mat4, Vec3, Vec4};
use modsmith_core::loadorder;
use modsmith_core::store::{ModRecord, Profile, Store};
use modsmith_core::collections;
use modsmith_core::download;
use modsmith_core::fomod::FomodStep;
use modsmith_core::games;
use modsmith_core::nexus::{self, NexusClient, NexusUsage};
use modsmith_core::records;
use modsmith_core::nxm;
use modsmith_core::migration::{self, ManagerImportOptions};
use modsmith_core::portability::{self, ImportProfileOptions};
use modsmith_core::{deploy, plugins as core_plugins};
use modsmith_studio::assets::AssetResolver;
use modsmith_studio::dds;
use modsmith_studio::materials;
use modsmith_studio::plugin;
use modsmith_studio::morph::MorphSession;
use modsmith_studio::nif::NifFile;
use modsmith_studio::slider;
use modsmith_studio::font::{FontAtlas, BASE_PX};
use modsmith_studio::nif::Mesh;
use modsmith_studio::weights::WeightEditor;
use serde::{Deserialize, Serialize};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Icon, Window, WindowId};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const STUDIO_SIDEBAR_WIDTH: f32 = 340.0;
const SIDEBAR_COLLAPSED_W: f32 = 16.0;
const MOD_CONTEXT_W: f32 = 220.0;
const MOD_CONTEXT_ITEM_H: f32 = 24.0;
const MOD_CATEGORY_SUB_W: f32 = 230.0;
const ROW_HEIGHT: f32 = 30.0;
const MENU_HEIGHT: f32 = 26.0;
const FILE_BUTTON_WIDTH: f32 = 70.0;
const MODS_TAB_X: f32 = 76.0;
const MODS_TAB_W: f32 = 58.0;
const STUDIO_TAB_X: f32 = 138.0;
const STUDIO_TAB_W: f32 = 64.0;
const MATERIALS_TAB_X: f32 = 206.0;
const MATERIALS_TAB_W: f32 = 96.0;
const RECORDS_TAB_X: f32 = 306.0;
const RECORDS_TAB_W: f32 = 82.0;
const WORKSPACE_TITLE_X: f32 = 394.0;
const RECORDS_PLUGIN_W: f32 = 276.0;
const RECORDS_SEARCH_Y: f32 = 32.0;
const RECORDS_SEARCH_H: f32 = 24.0;
const RECORDS_PLUGIN_TOP: f32 = 76.0;
const RECORDS_PLUGIN_ROW_H: f32 = 18.0;
const RECORDS_LIST_HEADER_Y: f32 = 84.0;
const RECORDS_LIST_TOP: f32 = 106.0;
const RECORDS_ROW_H: f32 = 20.0;

fn override_dialog_layout(width: f32, height: f32) -> (f32, f32, f32, f32) {
    let w = (width - 70.0)
        .clamp(520.0, 920.0)
        .min((width - 12.0).max(320.0));
    let h = (height - 50.0)
        .clamp(360.0, 620.0)
        .min((height - 12.0).max(280.0));
    ((width - w) * 0.5, (height - h) * 0.5, w, h)
}

fn override_save_rect(x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32, f32) {
    (x + w - 154.0, y + h - 76.0, 138.0, 26.0)
}

fn override_field_is_text(data: &[u8]) -> bool {
    !data.is_empty()
        && data.last() == Some(&0)
        && data[..data.len() - 1]
            .iter()
            .all(|byte| (*byte >= 0x20 && *byte < 0x7F) || *byte >= 0xA0)
}

fn override_field_text(data: &[u8]) -> String {
    let end = data.iter().position(|byte| *byte == 0).unwrap_or(data.len());
    String::from_utf8_lossy(&data[..end]).into_owned()
}

fn override_field_hex(data: &[u8]) -> String {
    data.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn valid_plugin_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !name.is_empty()
        && name.len() <= 120
        && !name.starts_with('.')
        && (lower.ends_with(".esp") || lower.ends_with(".esl"))
        && !name.contains('/')
        && !name.contains('\\')
        && !name.chars().any(char::is_control)
}

fn parse_added_override_field(input: &str) -> Result<(String, Vec<u8>, bool), String> {
    let trimmed = input.trim();
    let Some((signature_raw, rest_raw)) = trimmed.split_once(':') else {
        return Err("expected SIG:HEXBYTES, SIG:hex:HEXBYTES or SIG:text:TEXT".to_owned());
    };
    let signature = signature_raw.trim();
    if signature.len() != 4
        || !signature.is_ascii()
        || !signature.bytes().all(|byte| (0x20..=0x7E).contains(&byte))
    {
        return Err("subrecord signature must be exactly 4 printable ASCII bytes".to_owned());
    }
    if signature.eq_ignore_ascii_case("XXXX") {
        return Err("XXXX overflow subrecords are not supported".to_owned());
    }
    let rest = rest_raw.trim_start();
    if let Some(text) = rest.strip_prefix("text:") {
        if !text.is_ascii() || text.bytes().any(|byte| !(0x20..=0x7E).contains(&byte)) {
            return Err("text value must contain printable ASCII characters only".to_owned());
        }
        let mut data = text.as_bytes().to_vec();
        data.push(0);
        return Ok((signature.to_owned(), data, true));
    }
    let hex_source = rest.strip_prefix("hex:").unwrap_or(rest);
    let cleaned: String = hex_source
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    if !cleaned.is_empty() && !cleaned.len().is_multiple_of(2) {
        return Err("hex value must have an even number of digits".to_owned());
    }
    let mut data = Vec::with_capacity(cleaned.len() / 2);
    for index in (0..cleaned.len()).step_by(2) {
        let byte = u8::from_str_radix(&cleaned[index..index + 2], 16)
            .map_err(|_| "hex value contains non-hexadecimal characters".to_owned())?;
        data.push(byte);
    }
    let text_mode = override_field_is_text(&data);
    Ok((signature.to_owned(), data, text_mode))
}

fn compare_field_preview(data: &[u8]) -> String {
    if override_field_is_text(data) {
        let text = override_field_text(data);
        let shown: String = text.chars().take(60).collect();
        format!("text: {shown}")
    } else {
        let hex: String = data.iter().take(32).map(|byte| format!("{byte:02X}")).collect();
        if data.len() > 32 {
            format!("hex: {hex}...")
        } else {
            format!("hex: {hex}")
        }
    }
}

fn compare_columns_from_fields(
    conflict: &records::ConflictRecord,
    raw_fields: Vec<Vec<records::RawSubrecord>>,
    plugins: &[records::PluginFileInfo],
) -> Vec<CompareColumn> {
    conflict
        .providers
        .iter()
        .zip(raw_fields)
        .map(|(provider, fields)| {
            let is_base_game = plugins
                .iter()
                .find(|plugin| plugin.order == provider.plugin_order)
                .is_some_and(|plugin| plugin.base_game);
            CompareColumn {
                plugin_order: provider.plugin_order,
                plugin_name: provider.plugin_name.clone(),
                is_base_game,
                fields: fields
                    .into_iter()
                    .map(|field| CompareFieldData {
                        signature: field.signature,
                        data: field.data,
                    })
                    .collect(),
            }
        })
        .collect()
}

fn reorder_compare_columns(
    columns: &mut Vec<CompareColumn>,
    reference_order: usize,
    source_order: usize,
) -> (usize, usize) {
    // Reference first, then mod providers in load order, then base-game
    // columns in load order. Sorting by plugin order keeps other columns
    // stable when the reference cycles.
    columns.sort_by_key(|column| {
        let group = if column.plugin_order == reference_order {
            0
        } else if !column.is_base_game {
            1
        } else {
            2
        };
        (group, column.plugin_order)
    });
    let reference_col = columns
        .iter()
        .position(|column| column.plugin_order == reference_order)
        .unwrap_or(0);
    if reference_col != 0 {
        let reference = columns.remove(reference_col);
        columns.insert(0, reference);
    }
    let source_col = columns
        .iter()
        .position(|column| column.plugin_order == source_order)
        .unwrap_or(0);
    (0, source_col)
}

fn rebuild_compare_rows(
    columns: &[CompareColumn],
    reference_col: usize,
    source_col: usize,
) -> Vec<CompareFieldRow> {
    use std::collections::HashSet;
    let mut maps: Vec<HashMap<(String, usize), usize>> = Vec::with_capacity(columns.len());
    let mut column_keys: Vec<Vec<(String, usize)>> = Vec::with_capacity(columns.len());
    let mut signature_max: HashMap<String, usize> = HashMap::new();
    for column in columns {
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut map: HashMap<(String, usize), usize> = HashMap::new();
        let mut keys = Vec::with_capacity(column.fields.len());
        for (index, field) in column.fields.iter().enumerate() {
            let occurrence = *counts.entry(field.signature.clone()).or_insert(0);
            counts.insert(field.signature.clone(), occurrence + 1);
            let key = (field.signature.clone(), occurrence);
            map.insert(key.clone(), index);
            keys.push(key);
        }
        for (signature, count) in counts {
            signature_max
                .entry(signature)
                .and_modify(|max| *max = (*max).max(count))
                .or_insert(count);
        }
        maps.push(map);
        column_keys.push(keys);
    }
    let mut priority_cols = Vec::with_capacity(columns.len());
    priority_cols.push(reference_col);
    if source_col != reference_col {
        priority_cols.push(source_col);
    }
    for col in 0..columns.len() {
        if !priority_cols.contains(&col) {
            priority_cols.push(col);
        }
    }
    let mut seen: HashSet<(String, usize)> = HashSet::new();
    let mut keys: Vec<(String, usize)> = Vec::new();
    for col in priority_cols {
        for key in &column_keys[col] {
            if seen.insert(key.clone()) {
                keys.push(key.clone());
            }
        }
    }
    keys.into_iter()
        .map(|key| {
            let cells: Vec<Option<usize>> = maps
                .iter()
                .map(|map| map.get(&key).copied())
                .collect();
            let multi = signature_max.get(&key.0).copied().unwrap_or(1) > 1;
            let label = if multi {
                format!("{}[{}]", key.0, key.1 + 1)
            } else {
                key.0.clone()
            };
            let source_field = cells.get(source_col).copied().flatten();
            CompareFieldRow {
                label,
                signature: key.0.clone(),
                occurrence: key.1,
                cells,
                source_field,
            }
        })
        .collect()
}

fn sync_source_compare_fields(dialog: &mut OverrideDialog) {
    let fields: Vec<CompareFieldData> = dialog
        .fields
        .iter()
        .map(|field| CompareFieldData {
            signature: field.signature.clone(),
            data: field.data.clone(),
        })
        .collect();
    if let Some(column) = dialog.columns.get_mut(dialog.source_col) {
        column.fields = fields;
    }
}

fn add_missing_field_to_source(
    dialog: &mut OverrideDialog,
    row_index: usize,
) -> Result<(String, usize), String> {
    let Some(row) = dialog.field_rows.get(row_index).cloned() else {
        return Err("selected field row no longer exists".to_owned());
    };
    if row.source_field.is_some() {
        return Err(format!(
            "field {} already exists in editable source '{}'",
            row.label, dialog.source_plugin_name
        ));
    }
    let mut chosen: Option<(usize, Vec<u8>)> = None;
    let reference_col = dialog.reference_col;
    if reference_col != dialog.source_col
        && let Some(field_index) = row.cells.get(reference_col).copied().flatten()
        && let Some(column) = dialog.columns.get(reference_col)
        && let Some(field) = column.fields.get(field_index)
    {
        chosen = Some((reference_col, field.data.clone()));
    }
    if chosen.is_none() {
        for (column_index, column) in dialog.columns.iter().enumerate() {
            if column_index == dialog.source_col {
                continue;
            }
            if let Some(field_index) = row.cells.get(column_index).copied().flatten()
                && let Some(field) = column.fields.get(field_index)
            {
                chosen = Some((column_index, field.data.clone()));
                break;
            }
        }
    }
    let Some((from_col, data)) = chosen else {
        return Err(format!("no other provider has field {}", row.label));
    };
    let from_name = dialog
        .columns
        .get(from_col)
        .map(|column| column.plugin_name.clone())
        .unwrap_or_else(|| "provider".to_owned());
    let text_mode = override_field_is_text(&data);
    dialog.fields.push(OverrideFieldState {
        signature: row.signature.clone(),
        original: data.clone(),
        data,
        text_mode,
        added: true,
    });
    sync_source_compare_fields(dialog);
    let reference_col = dialog.reference_col;
    let source_col = dialog.source_col;
    dialog.field_rows = rebuild_compare_rows(&dialog.columns, reference_col, source_col);
    let new_index = dialog
        .field_rows
        .iter()
        .position(|field_row| {
            field_row.signature == row.signature && field_row.occurrence == row.occurrence
        })
        .unwrap_or(row_index);
    Ok((
        format!(
            "copied missing field {} from '{}' into editable source; press Enter again to edit",
            row.label, from_name
        ),
        new_index,
    ))
}

fn delete_override_field(
    dialog: &mut OverrideDialog,
    row_index: usize,
) -> Result<(String, usize), String> {
    let Some(row) = dialog.field_rows.get(row_index).cloned() else {
        return Err("selected field row no longer exists".to_owned());
    };
    let Some(source_field) = row.source_field else {
        return Err(format!(
            "field {} is not present in editable source '{}'",
            row.label, dialog.source_plugin_name
        ));
    };
    if source_field >= dialog.fields.len() {
        return Err("source field index is out of range".to_owned());
    }
    dialog.fields.remove(source_field);
    sync_source_compare_fields(dialog);
    let reference_col = dialog.reference_col;
    let source_col = dialog.source_col;
    dialog.field_rows = rebuild_compare_rows(&dialog.columns, reference_col, source_col);
    let new_index = dialog
        .field_rows
        .iter()
        .position(|field_row| {
            field_row.signature == row.signature && field_row.occurrence == row.occurrence
        })
        .unwrap_or_else(|| row_index.min(dialog.field_rows.len().saturating_sub(1)));
    Ok((
        format!(
            "removed field {} from editable override copy (source plugin untouched; Ctrl+S saves the deletion)",
            row.label
        ),
        new_index,
    ))
}

fn override_snapshot(dialog: &OverrideDialog) -> OverrideUndoSnapshot {
    OverrideUndoSnapshot {
        plugin_name: dialog.plugin_name.clone(),
        new_plugin_name: dialog.new_plugin_name.clone(),
        append_to_base: dialog.append_to_base,
        flags_hex: dialog.flags_hex.clone(),
        fields: dialog.fields.clone(),
    }
}

fn push_override_undo(dialog: &mut OverrideDialog, snapshot: OverrideUndoSnapshot) {
    dialog.undo_stack.push(snapshot);
    if dialog.undo_stack.len() > 50 {
        dialog.undo_stack.remove(0);
    }
    dialog.redo_stack.clear();
}

fn restore_override_snapshot(dialog: &mut OverrideDialog, snapshot: OverrideUndoSnapshot) {
    dialog.plugin_name = snapshot.plugin_name;
    dialog.new_plugin_name = snapshot.new_plugin_name;
    dialog.append_to_base = snapshot.append_to_base;
    dialog.flags_hex = snapshot.flags_hex;
    dialog.fields = snapshot.fields;
    dialog.edit_buffer = None;
    dialog.add_buffer = None;
    sync_source_compare_fields(dialog);
    let reference_col = dialog.reference_col;
    let source_col = dialog.source_col;
    dialog.field_rows = rebuild_compare_rows(&dialog.columns, reference_col, source_col);
    let rows = override_row_count(dialog);
    dialog.selected = dialog.selected.min(rows.saturating_sub(1));
    if dialog.selected < 2 {
        dialog.scroll = 0;
    } else {
        dialog.scroll = dialog
            .scroll
            .min(dialog.field_rows.len().saturating_sub(1));
    }
}

fn undo_override(dialog: &mut OverrideDialog) -> bool {
    let Some(previous) = dialog.undo_stack.pop() else {
        return false;
    };
    let current = override_snapshot(dialog);
    dialog.redo_stack.push(current);
    restore_override_snapshot(dialog, previous);
    true
}

fn redo_override(dialog: &mut OverrideDialog) -> bool {
    let Some(next) = dialog.redo_stack.pop() else {
        return false;
    };
    let current = override_snapshot(dialog);
    dialog.undo_stack.push(current);
    restore_override_snapshot(dialog, next);
    true
}

fn copy_reference_field_to_source(
    dialog: &mut OverrideDialog,
    row_index: usize,
) -> Result<(String, usize), String> {
    let Some(row) = dialog.field_rows.get(row_index).cloned() else {
        return Err("selected field row no longer exists".to_owned());
    };
    let reference_col = dialog.reference_col;
    if reference_col == dialog.source_col {
        return Err(
            "reference and editable source are the same column; press Enter to edit the value"
                .to_owned(),
        );
    }
    let Some(field_index) = row.cells.get(reference_col).copied().flatten() else {
        return Err(format!(
            "reference column '{}' has no value for field {}",
            dialog
                .columns
                .get(reference_col)
                .map(|column| column.plugin_name.as_str())
                .unwrap_or("?"),
            row.label
        ));
    };
    let reference_name = dialog
        .columns
        .get(reference_col)
        .map(|column| column.plugin_name.clone())
        .unwrap_or_else(|| "reference".to_owned());
    let Some(data) = dialog
        .columns
        .get(reference_col)
        .and_then(|column| column.fields.get(field_index))
        .map(|field| field.data.clone())
    else {
        return Err("reference field index is out of range".to_owned());
    };
    let text_mode = override_field_is_text(&data);
    if let Some(source_index) = row.source_field {
        let Some(field) = dialog.fields.get_mut(source_index) else {
            return Err("source field index is out of range".to_owned());
        };
        field.data = data;
        field.text_mode = text_mode;
    } else {
        dialog.fields.push(OverrideFieldState {
            signature: row.signature.clone(),
            original: data.clone(),
            data,
            text_mode,
            added: true,
        });
    }
    sync_source_compare_fields(dialog);
    let source_col = dialog.source_col;
    dialog.field_rows = rebuild_compare_rows(&dialog.columns, reference_col, source_col);
    let new_index = dialog
        .field_rows
        .iter()
        .position(|field_row| {
            field_row.signature == row.signature && field_row.occurrence == row.occurrence
        })
        .unwrap_or(row_index);
    Ok((
        format!(
            "copied field {} from reference '{}' into editable source; Ctrl+S saves the change",
            row.label, reference_name
        ),
        new_index,
    ))
}

fn arrange_compare_columns(
    owner: &str,
    mut columns: Vec<CompareColumn>,
    source_order: usize,
    chosen_reference: Option<usize>,
) -> (Vec<CompareColumn>, usize, usize, bool) {
    let owner_is_base = records::is_official_base_plugin(owner);
    let source_is_base = columns
        .iter()
        .find(|column| column.plugin_order == source_order)
        .is_some_and(|column| column.is_base_game);
    let non_base_orders: Vec<usize> = columns
        .iter()
        .filter(|column| !column.is_base_game)
        .map(|column| column.plugin_order)
        .collect();
    let reference_order = if !owner_is_base {
        columns
            .iter()
            .find(|column| column.plugin_name.eq_ignore_ascii_case(owner))
            .map(|column| column.plugin_order)
            .or_else(|| columns.first().map(|column| column.plugin_order))
            .unwrap_or(source_order)
    } else {
        chosen_reference
            .filter(|order| non_base_orders.contains(order))
            .or_else(|| (!source_is_base && non_base_orders.contains(&source_order)).then_some(source_order))
            .or_else(|| non_base_orders.last().copied())
            .unwrap_or(source_order)
    };
    let (reference_col, source_col) =
        reorder_compare_columns(&mut columns, reference_order, source_order);
    (columns, reference_col, source_col, !owner_is_base)
}

fn compare_cell_state(
    dialog: &OverrideDialog,
    row: &CompareFieldRow,
    col: usize,
) -> (Option<Vec<u8>>, bool, bool) {
    // Returns (data, is_source, edited_vs_source_original).
    let field_index = row.cells.get(col).copied().flatten();
    let source_index = row.source_field;
    if col == dialog.source_col {
        if let Some(index) = source_index
            && let Some(field) = dialog.fields.get(index)
        {
            return (
                Some(field.data.clone()),
                true,
                field.added || field.data != field.original,
            );
        }
        return (None, true, false);
    }
    let Some(index) = field_index else {
        return (None, false, false);
    };
    let Some(column) = dialog.columns.get(col) else {
        return (None, false, false);
    };
    let data = column.fields.get(index).map(|field| field.data.clone());
    (data, false, false)
}

fn override_row_count(dialog: &OverrideDialog) -> usize {
    2 + dialog.field_rows.len()
}

const OVERRIDE_TOP_ROWS_OFFSET: f32 = 80.0;
const OVERRIDE_FIELDS_TOP_OFFSET: f32 = 146.0;

fn override_visible_rows(height: f32) -> usize {
    let (_, _, _, h) = override_dialog_layout(800.0, height);
    ((h - OVERRIDE_FIELDS_TOP_OFFSET - 112.0) / 20.0)
        .floor()
        .max(2.0) as usize
}

fn override_row_label(dialog: &OverrideDialog, row: usize) -> (String, String, bool) {
    match row {
        0 => {
            if dialog.append_to_base {
                let value = dialog
                    .base
                    .as_ref()
                    .map(|base| format!("{} / {}", base.mod_name, dialog.plugin_name))
                    .unwrap_or_else(|| dialog.plugin_name.clone());
                ("Base target (T toggles new mod)".to_owned(), value, false)
            } else if dialog.base.is_some() {
                (
                    "New mod plugin file (T toggles base)".to_owned(),
                    dialog.plugin_name.clone(),
                    false,
                )
            } else {
                (
                    "Plugin file (.esp / .esl)".to_owned(),
                    dialog.plugin_name.clone(),
                    false,
                )
            }
        }
        1 => (
            "Record flags".to_owned(),
            dialog.flags_hex.clone(),
            false,
        ),
        _ => {
            let Some(field) = dialog.fields.get(row - 2) else {
                return (String::new(), String::new(), true);
            };
            let preview = if field.text_mode {
                format!("text: {}", override_field_text(&field.data))
            } else {
                let hex = override_field_hex(&field.data);
                let shown: String = hex.chars().take(48).collect();
                format!("hex: {}{}", shown, if hex.len() > 48 { "..." } else { "" })
            };
            (
                format!(
                    "{:03} {} [{} byte(s)]{}",
                    row - 2,
                    field.signature,
                    field.data.len(),
                    if field.data != field.original { " *" } else { "" }
                ),
                preview,
                field.text_mode,
            )
        }
    }
}

fn records_search_rect(width: f32) -> (f32, f32, f32, f32) {
    let x = RECORDS_PLUGIN_W + 12.0;
    (x, RECORDS_SEARCH_Y, (width - x - 100.0).max(120.0), RECORDS_SEARCH_H)
}

fn records_refresh_rect(width: f32) -> (f32, f32, f32, f32) {
    (width - 88.0, RECORDS_SEARCH_Y, 76.0, RECORDS_SEARCH_H)
}

fn records_list_width(width: f32) -> f32 {
    let main_x = RECORDS_PLUGIN_W + 12.0;
    let main_w = (width - main_x - 12.0).max(200.0);
    (main_w * 0.46)
        .clamp(180.0, 560.0)
        .min((main_w - 170.0).max(120.0))
}
const MODS_PANEL_WIDTH: f32 = 300.0;
const MODS_TOOLBAR_Y: f32 = 78.0;
const MODS_BUTTON_H: f32 = 24.0;
const MENU_WIDTH: f32 = 240.0;
const MENU_ITEM_HEIGHT: f32 = 24.0;
const LAYERS_WIDTH: f32 = 210.0;
const LAYER_ROW_HEIGHT: f32 = 20.0;
const LAYERS_HEADER_HEIGHT: f32 = 26.0;
const LIST_TOP: f32 = 92.0;
const EDIT_TOOLS_Y: f32 = 78.0;
const EDIT_TOOL_HEIGHT: f32 = 24.0;
const EDIT_TOOL_GAP: f32 = 3.0;
const EDIT_TOOL_COLS: usize = 6;
const EDIT_LIST_TOP: f32 = 134.0;
const TITLE_Y: f32 = 34.0;
const SUBTITLE_Y: f32 = 58.0;
const TRACK_LEFT: f32 = 205.0;
const TRACK_RIGHT: f32 = 325.0;
const WINDOW_BG: [f32; 4] = [0.04, 0.05, 0.07, 1.0];
/// NIF characters face +Y; after the Z-up→Y-up conversion and a 180° yaw
/// turn they face the camera straight-on (front view).
const DEFAULT_YAW: f32 = std::f32::consts::PI;
const DEFAULT_PITCH: f32 = 0.0;

const DIALOG_FONT_SCALE: f32 = 1.18;
const ACTION_COUNT: usize = 17;
const SETTINGS_ACTION_LABELS: [&str; ACTION_COUNT] = [
    "Toggle mannequin body",
    "Reset camera to front",
    "Toggle big/small weights",
    "Undo (sliders / edit)",
    "Redo (sliders / edit)",
    "Save preset (Sliders)",
    "Next preset (Sliders)",
    "Reset sliders (Sliders)",
    "Edit tool: Select",
    "Edit tool: Move",
    "Edit tool: Inflate",
    "Edit tool: Deflate",
    "Edit tool: Smooth",
    "Edit: select all",
    "Edit: clear selection",
    "Edit: nudge inflate (+/- one pixel)",
    "Edit: nudge deflate",
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    toggle_body: String,
    camera_reset: String,
    toggle_variant: String,
    undo: String,
    redo: String,
    save_preset: String,
    next_preset: String,
    reset_sliders: String,
    tool_select: String,
    tool_move: String,
    tool_inflate: String,
    tool_deflate: String,
    tool_smooth: String,
    select_all: String,
    clear_selection: String,
    nudge_plus: String,
    nudge_minus: String,
    nudge_pixels_per_wheel_notch: f32,
    rotate_speed: f32,
    smooth_strength: f32,
    inflate_drag_scale: f32,
    mods_font_px: f32,
    mods_group_by_category: bool,
    confirm_on_quit: bool,
    loot_sort: bool,
    last_profile: Option<String>,
    #[serde(default)]
    collapsed_categories: Vec<String>,
    settings_version: Option<u32>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            toggle_body: "b".to_owned(),
            camera_reset: "f".to_owned(),
            toggle_variant: "v".to_owned(),
            undo: "z".to_owned(),
            redo: "y".to_owned(),
            save_preset: "s".to_owned(),
            next_preset: "p".to_owned(),
            reset_sliders: "r".to_owned(),
            tool_select: "1".to_owned(),
            tool_move: "2".to_owned(),
            tool_inflate: "3".to_owned(),
            tool_deflate: "4".to_owned(),
            tool_smooth: "5".to_owned(),
            select_all: "a".to_owned(),
            clear_selection: "c".to_owned(),
            nudge_plus: "+".to_owned(),
            nudge_minus: "-".to_owned(),
            nudge_pixels_per_wheel_notch: 1.0,
            rotate_speed: 0.008,
            smooth_strength: 0.25,
            inflate_drag_scale: 1.0,
            mods_font_px: 14.0,
            mods_group_by_category: true,
            confirm_on_quit: true,
            loot_sort: true,
            last_profile: None,
            collapsed_categories: Vec::new(),
            settings_version: Some(3),
        }
    }
}

impl Settings {
    fn load(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => {
                let legacy = serde_json::from_slice::<serde_json::Value>(&bytes)
                    .ok()
                    .is_some_and(|value| value.get("settings_version").is_none());
                match serde_json::from_slice::<Settings>(&bytes) {
                    Ok(mut settings) => {
                        // v3: default font is 14px; migrate old 10/12px defaults.
                        if legacy || settings.settings_version.unwrap_or(0) < 3 {
                            if (settings.mods_font_px - 10.0).abs() < 0.01
                                || (settings.mods_font_px - 12.0).abs() < 0.01
                            {
                                settings.mods_font_px = 14.0;
                            }
                            settings.settings_version = Some(3);
                        }
                        settings
                    }
                    Err(error) => {
                        eprintln!("settings {}: {error}; using defaults", path.display());
                        Settings::default()
                    }
                }
            },
            Err(_) => Settings::default(),
        }
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, bytes).map_err(|e| e.to_string())
    }

    fn binding(&self, index: usize) -> &str {
        match index {
            0 => &self.toggle_body,
            1 => &self.camera_reset,
            2 => &self.toggle_variant,
            3 => &self.undo,
            4 => &self.redo,
            5 => &self.save_preset,
            6 => &self.next_preset,
            7 => &self.reset_sliders,
            8 => &self.tool_select,
            9 => &self.tool_move,
            10 => &self.tool_inflate,
            11 => &self.tool_deflate,
            12 => &self.tool_smooth,
            13 => &self.select_all,
            14 => &self.clear_selection,
            15 => &self.nudge_plus,
            _ => &self.nudge_minus,
        }
    }

    fn set_binding(&mut self, index: usize, value: String) {
        match index {
            0 => self.toggle_body = value,
            1 => self.camera_reset = value,
            2 => self.toggle_variant = value,
            3 => self.undo = value,
            4 => self.redo = value,
            5 => self.save_preset = value,
            6 => self.next_preset = value,
            7 => self.reset_sliders = value,
            8 => self.tool_select = value,
            9 => self.tool_move = value,
            10 => self.tool_inflate = value,
            11 => self.tool_deflate = value,
            12 => self.tool_smooth = value,
            13 => self.select_all = value,
            14 => self.clear_selection = value,
            15 => self.nudge_plus = value,
            _ => self.nudge_minus = value,
        }
    }

    fn row_count() -> usize {
        ACTION_COUNT + 13
    }

    fn row_label(index: usize) -> String {
        if index < ACTION_COUNT {
            SETTINGS_ACTION_LABELS[index].to_owned()
        } else {
            match index - ACTION_COUNT {
                0 => "Wheel nudge pixels per notch".to_owned(),
                1 => "Camera rotate speed (rad/px)".to_owned(),
                2 => "Smooth strength".to_owned(),
                3 => "Inflate/deflate drag scale".to_owned(),
                4 => "Mods/profiles font size (px)".to_owned(),
                5 => "Confirm before quitting".to_owned(),
                6 => "Nexus API key".to_owned(),
                7 => "Mods list: group by category".to_owned(),
                8 => "Fallout 4 install path (Enter to set)".to_owned(),
                9 => "Fallout 4 Proton/Wine prefix path".to_owned(),
                10 => "Fallout 4 launch command (optional)".to_owned(),
                11 => "Games: add/manage installed games (Enter)".to_owned(),
                _ => "Plugins: sort with LOOT masterlist (Sync Plugins)".to_owned(),
            }
        }
    }

    fn row_value(&self, index: usize) -> String {
        if index < ACTION_COUNT {
            format!("'{}'", self.binding(index))
        } else {
            match index - ACTION_COUNT {
                0 => format!("{:.2}", self.nudge_pixels_per_wheel_notch),
                1 => format!("{:.4}", self.rotate_speed),
                2 => format!("{:.2}", self.smooth_strength),
                3 => format!("{:.2}", self.inflate_drag_scale),
                4 => format!("{:.0} px", self.mods_font_px),
                5 => if self.confirm_on_quit { "on" } else { "off" }.to_owned(),
                6 => String::new(),
                7 => if self.mods_group_by_category { "on" } else { "off" }.to_owned(),
                11 => if self.loot_sort { "on" } else { "off" }.to_owned(),
                _ => String::new(),
            }
        }
    }

    fn adjust_numeric(&mut self, index: usize, direction: f32) {
        let offset = index.saturating_sub(ACTION_COUNT);
        if offset == 5 {
            self.confirm_on_quit = !self.confirm_on_quit;
            return;
        }
        if offset == 6 {
            return;
        }
        if offset == 12 {
            self.loot_sort = !self.loot_sort;
            return;
        }
        if offset >= 8 {
            return;
        }
        if offset == 7 {
            self.mods_group_by_category = !self.mods_group_by_category;
            return;
        }
        if offset == 4 {
            self.mods_font_px = (self.mods_font_px + direction * 1.0).clamp(7.0, 24.0);
            return;
        }
        match offset {
            0 => {
                self.nudge_pixels_per_wheel_notch =
                    (self.nudge_pixels_per_wheel_notch + direction * 0.25).clamp(0.05, 10.0);
            }
            1 => {
                self.rotate_speed =
                    (self.rotate_speed + direction * 0.001).clamp(0.0005, 0.05);
            }
            2 => {
                self.smooth_strength =
                    (self.smooth_strength + direction * 0.05).clamp(0.01, 1.0);
            }
            _ => {
                self.inflate_drag_scale =
                    (self.inflate_drag_scale + direction * 0.1).clamp(0.1, 5.0);
            }
        }
    }
}

fn default_settings_path() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(dir).join("modsmith").join("studio-gui.json");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join(".config")
            .join("modsmith")
            .join("studio-gui.json");
    }
    PathBuf::from("studio-gui.json")
}

fn ch_is_quit(key: &Key) -> bool {
    matches!(key, Key::Character(ch) if ch.eq_ignore_ascii_case("q"))
}

fn key_is(key: &Key, binding: &str) -> bool {
    match key {
        Key::Character(ch) => {
            !binding.is_empty()
                && (ch.eq_ignore_ascii_case(binding)
                    || (binding == "+" && ch == "=")
                    || (binding == "-" && ch == "_"))
        }
        _ => false,
    }
}

fn studio_available_for_profile_game(game: Option<&str>) -> bool {
    game.is_none_or(|game| game.eq_ignore_ascii_case("fo4"))
}

#[derive(Parser)]
#[command(name = "studio-gui", about = "ModSmith Studio: native Wayland slider preview (BodySlide-compatible)")]
struct Args {
    /// BodySlide data directory (contains SliderSets/ and ShapeData/)
    #[arg(long)]
    dir: PathBuf,
    #[arg(long)]
    set: String,
    #[arg(long)]
    preset: Option<String>,
    /// Slider value in percent, e.g. --value Breasts=40 (repeatable)
    #[arg(long = "value")]
    values: Vec<String>,
    /// Quit after N frames (0 = run until closed; useful for smoke tests)
    #[arg(long, default_value_t = 0)]
    max_frames: u32,
    /// Shape to paint weights on (defaults to the first shape of the set)
    #[arg(long)]
    paint_shape: Option<String>,
    /// Where to save painted weights (key S in weights mode)
    #[arg(long)]
    weights_out: Option<PathBuf>,
    /// Preset name used when saving the current slider values (key S in sliders mode)
    #[arg(long, default_value = "SavedPreset")]
    preset_save_name: String,
    /// Loose Data/texture directory for preview textures (repeatable)
    #[arg(long = "texture-dir")]
    texture_dirs: Vec<PathBuf>,
    /// FO4 BA2 archive used to resolve preview textures (repeatable)
    #[arg(long = "texture-ba2")]
    texture_ba2s: Vec<PathBuf>,
    /// Body slider set used ONLY as a preview mannequin/reference (never exported)
    #[arg(long)]
    mannequin_set: Option<String>,
    /// BodySlide directory for --mannequin-set (defaults to --dir)
    #[arg(long)]
    mannequin_dir: Option<PathBuf>,
    /// Additional preset XML file to load (repeatable; e.g. a game/mod preset like Ess.xml)
    #[arg(long = "preset-file")]
    preset_files: Vec<PathBuf>,
    /// Preset for the preview mannequin/body (default: auto from the mannequin's
    /// BodySlide/game presets; use 'none' for raw body defaults)
    #[arg(long)]
    mannequin_preset: Option<String>,
    /// Start with the preview mannequin hidden (toggle with B)
    #[arg(long)]
    mannequin_hidden: bool,
    /// Start mode: sliders (default), weights or edit
    #[arg(long, default_value = "sliders")]
    start_mode: String,
    /// Start edit tool: select (default), move, inflate, deflate, smooth, lasso or brush
    #[arg(long, default_value = "select")]
    start_tool: String,
    /// Settings JSON path (default: $XDG_CONFIG_HOME/modsmith/studio-gui.json)
    #[arg(long)]
    settings: Option<PathBuf>,
    /// Start workspace: mods (default), studio or materials
    #[arg(long, default_value = "mods")]
    start_workspace: String,
    /// Start with the Mods Collections & Downloads dialog open (screenshot/agent testing)
    #[arg(long)]
    open_collections: bool,
    /// Start with the Collection Tools dialog open (also opens Collections; agent testing)
    #[arg(long)]
    open_collection_tools: bool,
    /// Start with the Games manager dialog open (agent testing)
    #[arg(long)]
    open_games: bool,
    /// Start with the FOMOD Configure dialog open for this mod id (Mods workspace)
    #[arg(long)]
    open_fomod: Option<String>,
    /// Start with a new empty-mannequin Studio project
    #[arg(long)]
    new_empty: bool,
    /// Start with the Import Clothing dialog open (Studio workspace)
    #[arg(long)]
    open_import: bool,
    /// Start with the Load Preset dialog open (Studio workspace)
    #[arg(long)]
    open_preset: bool,
    /// Start with the Nexus Download dialog open (Mods workspace)
    #[arg(long)]
    open_nexus: bool,
    /// Start with the Batch Build dialog open (Studio workspace)
    #[arg(long)]
    open_batch: bool,
    /// Initial logical window size WxH (default: fits the primary monitor, laptop-friendly)
    #[arg(long)]
    window_size: Option<String>,
    /// Start with alpha cutout enabled for textures that contain transparent pixels
    #[arg(long)]
    alpha_cutout: bool,
    /// Start with the Material Swap dialog open (screenshot/agent testing)
    #[arg(long)]
    open_materials: bool,
    /// Extra material library root (Data/mod root containing Materials/; repeatable)
    #[arg(long = "material-root")]
    material_roots: Vec<PathBuf>,
    /// Start with the archive Data-folder chooser open for this archive (Mods workspace)
    #[arg(long)]
    open_archive: Option<PathBuf>,
    /// Start with the Convert to Body dialog open (Studio workspace)
    #[arg(long)]
    open_convert: bool,
    /// Start with the Export Profile path prompt open (Mods workspace)
    #[arg(long)]
    open_profile_export: bool,
    /// Start with the Import Profile path prompt open (Mods workspace)
    #[arg(long)]
    open_profile_import: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    New,
    Open,
    ImportClothing,
    SaveProject,
    SaveProjectAs,
    BuildMod,
    BatchBuild,
    ConvertToBody,
    MaterialSwap,
    ExportNif,
    LoadPreset,
    SavePreset,
    SavePresetAs,
    Conform,
    Controls,
    Settings,
    Quit,
}

impl MenuAction {
    const ALL: [MenuAction; 17] = [
        MenuAction::New,
        MenuAction::Open,
        MenuAction::ImportClothing,
        MenuAction::SaveProject,
        MenuAction::SaveProjectAs,
        MenuAction::BuildMod,
        MenuAction::BatchBuild,
        MenuAction::ConvertToBody,
        MenuAction::MaterialSwap,
        MenuAction::ExportNif,
        MenuAction::LoadPreset,
        MenuAction::SavePreset,
        MenuAction::SavePresetAs,
        MenuAction::Conform,
        MenuAction::Controls,
        MenuAction::Settings,
        MenuAction::Quit,
    ];

    fn label(self) -> &'static str {
        match self {
            MenuAction::New => "New (empty mannequin)  (Ctrl+N)",
            MenuAction::Open => "Open...  (Ctrl+O)",
            MenuAction::ImportClothing => "Import Clothing...  (Ctrl+I)",
            MenuAction::SaveProject => "Save Project  (Ctrl+S)",
            MenuAction::SaveProjectAs => "Save Project As...  (Ctrl+Shift+S)",
            MenuAction::BuildMod => "Build Mod...  (Ctrl+B)",
            MenuAction::BatchBuild => "Batch Build...  (Ctrl+Shift+B)",
            MenuAction::ConvertToBody => "Convert to Body...  (Ctrl+Shift+C)",
            MenuAction::MaterialSwap => "Material Swap...  (Ctrl+M)",
            MenuAction::ExportNif => "Export NIF...  (Ctrl+E)",
            MenuAction::LoadPreset => "Load Preset...  (Ctrl+L)",
            MenuAction::SavePreset => "Save Preset",
            MenuAction::SavePresetAs => "Save Preset As...",
            MenuAction::Conform => "Conform to Mannequin Body",
            MenuAction::Controls => "Controls / Help...  (F1)",
            MenuAction::Settings => "Settings...",
            MenuAction::Quit => "Quit",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PromptAction {
    OpenProject,
    SaveProjectAs,
    ExportNif,
    SavePresetAs,
    ImportPreset,
    InstallMod,
    NewProfile,
    ExportProfile,
    ImportProfile,
    NewRecordsBase,
    SetWorkbenchArmor,
    SetNexusKey,
    SetFo4GamePath,
    SetFo4PrefixPath,
    SetFo4LaunchCommand,
    SetCp2077GamePath,
    SetStarfieldGamePath,
    NewCategory,
    RenameMod,
}

struct Prompt {
    title: String,
    hint: String,
    value: String,
    action: PromptAction,
    secret: bool,
}

struct BuildDialog {
    selected: usize,
    mod_name: String,
    craft_name: String,
    first_person: String,
    profile: String,
    bundle_textures: bool,
    message: String,
}

#[derive(Clone)]
struct ConvertDialog {
    selected: usize,
    target_dir: String,
    target_set: String,
    target_sets: Vec<String>,
    source_label: String,
    mode: usize,
    mod_name: String,
    out_nif: String,
    profile: String,
    bundle_textures: bool,
    plan: Option<modsmith_studio::convert::ConversionPlan>,
    preview_error: Option<String>,
    message: String,
}

type ConvertSourceData = (
    slider::SliderSet,
    BTreeMap<String, f32>,
    BTreeMap<String, f32>,
    String,
);

const CONVERT_FIELD_COUNT: usize = 9;
const CONVERT_MODE_LABELS: [&str; 2] = ["Build target body", "Conform current outfit"];

impl ConvertDialog {
    fn field_label(index: usize) -> &'static str {
        match index {
            0 => "Target BodySlide dir (blank = current + mannequin dirs; Enter refreshes)",
            1 => "Target body set (Left/Right cycles; e.g. CBBE Body Physics / 3BBB)",
            2 => "Action (Left/Right cycles)",
            3 => "Mod name (body mode; store; blank = NIF only)",
            4 => "Output NIF path (body mode; used when mod name blank)",
            5 => "Profile to enable (body mode; Left/Right picks)",
            6 => "Bundle textures from texture-dir/BA2 (body mode; Enter toggles)",
            7 => "CONVERT",
            _ => "CANCEL",
        }
    }
}

const BUILD_FIELD_COUNT: usize = 7;

impl BuildDialog {
    fn field_label(index: usize) -> &'static str {
        match index {
            0 => "Mod name (store)",
            1 => "Craftable item name (blank = asset-only mod)",
            2 => "First-person NIF path (optional; morphed with current preset)",
            3 => "Profile to enable (optional; Left/Right picks)",
            4 => "Bundle textures from texture-dir/BA2",
            5 => "BUILD MOD",
            _ => "CANCEL",
        }
    }
}

#[derive(Clone)]
struct BatchDialog {
    selected: usize,
    preset: String,
    filter: String,
    mod_name: String,
    output_dir: String,
    first_person_nif: String,
    first_person_raw: bool,
    profile: String,
    conflict: usize,
    message: String,
    busy: bool,
}

#[derive(Clone)]
struct OverrideFieldState {
    signature: String,
    original: Vec<u8>,
    data: Vec<u8>,
    text_mode: bool,
    added: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct RecordsBaseTarget {
    mod_id: String,
    mod_name: String,
    plugin_name: String,
}

fn records_base_state_path() -> Option<PathBuf> {
    Store::open_default()
        .ok()
        .map(|store| store.root().join("state").join("records_base.json"))
}

fn load_records_base_target() -> Option<RecordsBaseTarget> {
    let path = records_base_state_path()?;
    let bytes = std::fs::read(path).ok()?;
    let target: RecordsBaseTarget = serde_json::from_slice(&bytes).ok()?;
    let store = Store::open_default().ok()?;
    let record = store.load_mod(&target.mod_id).ok()?;
    if record
        .files
        .iter()
        .any(|file| file.path.eq_ignore_ascii_case(&target.plugin_name))
        && store
            .mod_content_path(&target.mod_id, &target.plugin_name)
            .is_file()
    {
        Some(target)
    } else {
        None
    }
}

fn save_records_base_target(target: &RecordsBaseTarget) {
    let Some(path) = records_base_state_path() else {
        return;
    };
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return;
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(target) {
        let _ = std::fs::write(path, bytes);
    }
}

#[derive(Clone)]
struct CompareFieldData {
    signature: String,
    data: Vec<u8>,
}

#[derive(Clone)]
struct CompareColumn {
    plugin_order: usize,
    plugin_name: String,
    is_base_game: bool,
    fields: Vec<CompareFieldData>,
}

#[derive(Clone)]
struct CompareFieldRow {
    label: String,
    signature: String,
    occurrence: usize,
    cells: Vec<Option<usize>>,
    source_field: Option<usize>,
}

#[derive(Clone)]
struct PluginBrowseState {
    plugin_order: usize,
    plugin_name: String,
    records: Vec<records::PluginRecordSummary>,
}

#[derive(Clone)]
struct OverrideUndoSnapshot {
    plugin_name: String,
    new_plugin_name: String,
    append_to_base: bool,
    flags_hex: String,
    fields: Vec<OverrideFieldState>,
}

#[derive(Clone)]
struct OverrideDialog {
    source_plugin_order: usize,
    source_plugin_name: String,
    source_plugin_path: String,
    source_offset: u64,
    record_key: String,
    signature: String,
    flags_hex: String,
    plugin_name: String,
    base: Option<RecordsBaseTarget>,
    append_to_base: bool,
    new_plugin_name: String,
    fields: Vec<OverrideFieldState>,
    owner_name: String,
    columns: Vec<CompareColumn>,
    field_rows: Vec<CompareFieldRow>,
    reference_col: usize,
    reference_locked: bool,
    source_col: usize,
    selected: usize,
    scroll: usize,
    edit_buffer: Option<String>,
    add_buffer: Option<String>,
    message: String,
    undo_stack: Vec<OverrideUndoSnapshot>,
    redo_stack: Vec<OverrideUndoSnapshot>,
}

#[derive(Clone, Debug, Default)]
struct BatchUiProgress {
    completed: usize,
    total: usize,
    current_set: Option<String>,
    built: usize,
    skipped: usize,
    failed: usize,
}

struct BatchUiOutcome {
    message: String,
    installed_mod: bool,
}

const BATCH_FIELD_COUNT: usize = 10;
const BATCH_CONFLICT_POLICIES: [&str; 4] = ["skip", "first", "last", "error"];

impl BatchDialog {
    fn field_label(index: usize) -> String {
        match index {
            0 => "Preset / values (blank = current Studio sliders; \"-\" = defaults)".to_owned(),
            1 => "Set name filter (blank = all sets)".to_owned(),
            2 => "Mod name (store; blank = no mod)".to_owned(),
            3 => "Output dir (optional; Data layout Meshes/...)".to_owned(),
            4 => "First-person source NIF (optional; morphed per set)".to_owned(),
            5 => "First-person copy raw (no morph; Enter/Space toggles)".to_owned(),
            6 => "Profile to enable (optional; Left/Right picks)".to_owned(),
            7 => "Conflict policy (Enter/Left/Right cycles: skip/first/last/error)".to_owned(),
            8 => "BUILD BATCH".to_owned(),
            _ => "CANCEL".to_owned(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MaterialFocus {
    Slots,
    Filter,
    Library,
    InstallToggle,
    WorkbenchToggle,
    Apply,
    Cancel,
}

struct MaterialSlotUi {
    key: String,
    shapes: Vec<String>,
    material: String,
    normalized_material: Option<String>,
    swatch: Vec<[u8; 3]>,
    replacement: Option<usize>,
    replacement_preview: Option<usize>,
}

struct MaterialSwapDialog {
    target_label: String,
    target_nif: PathBuf,
    mesh_path: String,
    mod_base_name: String,
    category: String,
    studio_target: bool,
    extra_targets: Vec<materials::MaterialSwapTarget>,
    slots: Vec<MaterialSlotUi>,
    selected_slot: usize,
    slot_scroll: usize,
    library: Vec<materials::MaterialEntry>,
    filtered: Vec<usize>,
    filter: String,
    selected_material: Option<usize>,
    library_scroll: usize,
    focus: MaterialFocus,
    install_profile: Option<String>,
    enable_in_profile: bool,
    workbench_mode: bool,
    override_armor: Option<plugin::ArmorOverrideSpec>,
    message: String,
    resolver: Option<AssetResolver>,
    library_swatches: HashMap<String, Vec<[u8; 3]>>,
    preview_meshes: Vec<Mesh>,
    preview_extra_textures: Vec<LoadedTexture>,
    preview_texture_cache: HashMap<String, Option<usize>>,
    shape_original_textures: HashMap<String, usize>,
}

const MATERIAL_ROW_H: f32 = 48.0;

struct MaterialDialogLayout {
    x: f32,
    width: f32,
    preview_rect: (f32, f32, f32, f32),
    slots_rect: (f32, f32, f32, f32),
    filter_rect: (f32, f32, f32, f32),
    library_rect: (f32, f32, f32, f32),
    slots_rows: usize,
    library_rows: usize,
    toggle_rect: (f32, f32, f32, f32),
    workbench_rect: (f32, f32, f32, f32),
    apply_rect: (f32, f32, f32, f32),
    cancel_rect: (f32, f32, f32, f32),
}

fn material_dialog_layout(state_width: f32, state_height: f32) -> MaterialDialogLayout {
    let x = 14.0;
    let width = (state_width - 28.0).max(300.0);
    let gap = 10.0;
    let left_w = ((width - gap) * 0.42).max(170.0);
    let right_w = (width - gap - left_w).max(150.0);
    let left_x = x;
    let right_x = left_x + left_w + gap;
    let content_top = MENU_HEIGHT + 66.0;
    let content_bottom = (state_height - 58.0).max(content_top + 100.0);
    let available = (content_bottom - content_top).max(100.0);
    let preview_h = (available * 0.52)
        .clamp(110.0, 340.0)
        .min((available - 104.0).max(80.0));
    let preview_rect = (left_x, content_top, left_w, preview_h);
    let slots_header_y = content_top + preview_h + 10.0;
    let slots_top = slots_header_y + 19.0;
    let slots_rect = (
        left_x,
        slots_top,
        left_w,
        (content_bottom - slots_top).max(48.0),
    );
    let filter_rect = (right_x, content_top, right_w, 24.0);
    let library_rect = (
        right_x,
        content_top + 30.0,
        right_w,
        (content_bottom - (content_top + 30.0)).max(48.0),
    );
    let slots_rows = ((slots_rect.3 / MATERIAL_ROW_H).floor().max(1.0)) as usize;
    let library_rows = ((library_rect.3 / MATERIAL_ROW_H).floor().max(1.0)) as usize;
    let button_y = state_height - 40.0;
    let cancel_w = 82.0;
    let apply_w = 164.0;
    let cancel_rect = (x + width - cancel_w, button_y, cancel_w, 26.0);
    let apply_rect = (cancel_rect.0 - 8.0 - apply_w, button_y, apply_w, 26.0);
    let half_w = ((apply_rect.0 - x - 16.0) / 2.0).max(60.0);
    let toggle_rect = (x, button_y, half_w, 26.0);
    let workbench_rect = (x + half_w + 8.0, button_y, (half_w - 8.0).max(56.0), 26.0);
    MaterialDialogLayout {
        x,
        width,
        preview_rect,
        slots_rect,
        filter_rect,
        library_rect,
        slots_rows,
        library_rows,
        toggle_rect,
        workbench_rect,
        apply_rect,
        cancel_rect,
    }
}

fn refresh_material_filter(dialog: &mut MaterialSwapDialog) {
    let terms: Vec<String> = dialog
        .filter
        .split_whitespace()
        .map(|term| term.to_ascii_lowercase())
        .collect();
    let previous = dialog.selected_material;
    let library = &dialog.library;
    dialog.filtered = library
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            if terms.is_empty() {
                return true;
            }
            let haystack = format!(
                "{} {} {} {} {}",
                entry.name,
                entry.data_path,
                entry.source_label,
                entry.diffuse.as_deref().unwrap_or(""),
                entry.textures.join(" ")
            )
            .to_ascii_lowercase();
            terms.iter().all(|term| haystack.contains(term))
        })
        .map(|(index, _)| index)
        .collect();
    if previous.is_some_and(|index| dialog.filtered.contains(&index)) {
        dialog.selected_material = previous;
    } else {
        dialog.selected_material = dialog.filtered.first().copied();
    }
    dialog.library_scroll = 0;
}

fn draw_material_swatch(
    ui: &mut UiBuilder,
    x: f32,
    y: f32,
    size: f32,
    grid: &[[u8; 3]],
    screen: (f32, f32),
) {
    ui.rect(x - 1.0, y - 1.0, size + 2.0, size + 2.0, [0.28, 0.33, 0.40], screen);
    let cell = size / 4.0;
    for index in 0..16usize {
        let color = grid.get(index).copied().unwrap_or([48, 54, 64]);
        let gx = (index % 4) as f32;
        let gy = (index / 4) as f32;
        ui.rect(
            x + gx * cell,
            y + gy * cell,
            cell + 0.5,
            cell + 0.5,
            [
                color[0] as f32 / 255.0,
                color[1] as f32 / 255.0,
                color[2] as f32 / 255.0,
            ],
            screen,
        );
    }
}

#[derive(Clone, Copy)]
enum PreviewTexRef {
    Base(usize),
    Extra(usize),
}

struct PreviewDrawRange {
    first_index: u32,
    index_count: u32,
    texture: Option<PreviewTexRef>,
}

struct MaterialPreviewRender {
    mvp: Mat4,
    model: Mat4,
    ranges: Vec<PreviewDrawRange>,
    rect: (f32, f32, f32, f32),
}

struct MaterialPreviewData {
    vertices: Vec<MeshVertex>,
    indices: Vec<u32>,
    ranges: Vec<PreviewDrawRange>,
    center: Vec3,
    radius: f32,
}

fn load_material_preview_texture(
    entry: &materials::MaterialEntry,
    resolver: &AssetResolver,
) -> Option<LoadedTexture> {
    let diffuse = entry.diffuse.as_ref()?;
    let bytes = resolver.read(diffuse).ok()??;
    let (width, height, rgba) = dds::decode_dds(&bytes).ok()?;
    let has_alpha = texture_has_cutout_alpha(&rgba);
    let normal = entry
        .normal
        .as_ref()
        .and_then(|path| load_aux_texture(resolver, path));
    let specular = entry
        .specular
        .as_ref()
        .and_then(|path| load_aux_texture(resolver, path));
    Some(LoadedTexture {
        width,
        height,
        rgba,
        has_alpha,
        normal,
        specular,
    })
}

fn load_nif_preview_texture(
    paths: &[String],
    resolver: &AssetResolver,
) -> Option<LoadedTexture> {
    let lower = |path: &&String| path.to_ascii_lowercase();
    let diffuse = paths
        .iter()
        .find(|path| lower(path).ends_with("_d.dds"))
        .or_else(|| {
            paths.iter().find(|path| {
                let low = lower(path);
                !low.ends_with("_n.dds") && !low.ends_with("_s.dds")
            })
        })
        .or_else(|| paths.first())?;
    let bytes = resolver.read(diffuse).ok()??;
    let (width, height, rgba) = dds::decode_dds(&bytes).ok()?;
    let has_alpha = texture_has_cutout_alpha(&rgba);
    let normal = paths
        .iter()
        .find(|path| path.to_ascii_lowercase().ends_with("_n.dds"))
        .and_then(|path| load_aux_texture(resolver, path));
    let specular = paths
        .iter()
        .find(|path| path.to_ascii_lowercase().ends_with("_s.dds"))
        .and_then(|path| load_aux_texture(resolver, path));
    Some(LoadedTexture {
        width,
        height,
        rgba,
        has_alpha,
        normal,
        specular,
    })
}

#[derive(Clone)]
struct ArchiveLayoutDialog {
    archive_path: PathBuf,
    report: modsmith_core::store::ArchiveLayoutReport,
    selected: usize,
    scroll: usize,
    message: String,
}

struct ArchiveLayoutDialogLayout {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    list_top: f32,
    row_height: f32,
    max_rows: usize,
    install: (f32, f32, f32, f32),
    cancel: (f32, f32, f32, f32),
}

fn archive_layout_dialog_layout(state_width: f32, state_height: f32) -> ArchiveLayoutDialogLayout {
    let width = (state_width - 70.0)
        .clamp(420.0, 840.0)
        .min((state_width - 12.0).max(300.0));
    let height = (state_height - 60.0)
        .clamp(320.0, 600.0)
        .min((state_height - 12.0).max(260.0));
    let x = ((state_width - width) * 0.5).max(0.0);
    let y = ((state_height - height) * 0.5).max(0.0);
    let list_top = y + 100.0;
    let row_height = 38.0;
    let max_rows = (((y + height - 48.0 - list_top) / row_height)
        .floor()
        .max(1.0)) as usize;
    let button_y = y + height - 40.0;
    let cancel = (x + width - 16.0 - 82.0, button_y, 82.0, 24.0);
    let install = (cancel.0 - 8.0 - 96.0, button_y, 96.0, 24.0);
    ArchiveLayoutDialogLayout {
        x,
        y,
        width,
        height,
        list_top,
        row_height,
        max_rows,
        install,
        cancel,
    }
}

fn collect_nifs_ci(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            collect_nifs_ci(&path, out, depth + 1);
        } else if file_type.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("nif"))
        {
            out.push(path);
        }
    }
}

fn find_mod_main_nif(root: &Path) -> Option<(PathBuf, String)> {
    let mut nifs = Vec::new();
    collect_nifs_ci(root, &mut nifs, 0);
    nifs.sort_by_key(|path| path.to_string_lossy().to_ascii_lowercase());
    let chosen = nifs
        .iter()
        .find(|path| {
            !path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| stem.to_ascii_lowercase().contains("_1st"))
        })
        .or_else(|| nifs.first())?;
    let relative = chosen.strip_prefix(root).ok()?;
    let raw = relative
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => Some(value.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    let mesh_path = materials::normalize_mesh_path(&raw).ok()?;
    Some((chosen.clone(), mesh_path))
}

fn collect_gui_material_roots(
    explicit_roots: &[PathBuf],
    target_nif: &Path,
) -> Vec<materials::MaterialRoot> {
    let mut roots: Vec<materials::MaterialRoot> = Vec::new();
    let mut push_root = |label: String, path: PathBuf| {
        if path.is_dir() && !roots.iter().any(|existing| existing.path == path) {
            roots.push(materials::MaterialRoot { label, path });
        }
    };
    for root in explicit_roots {
        let label = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| root.display().to_string());
        push_root(label, root.clone());
    }
    if let Ok(store) = Store::open_default()
        && let Ok(mods) = store.list_mods()
    {
        for record in mods {
            let is_fo4 = record
                .game
                .as_deref()
                .and_then(modsmith_core::store::canonical_game)
                .is_none_or(|game| game == "fo4");
            if is_fo4 {
                let path = store.mod_root(&record.id);
                push_root(record.name.clone(), path);
            }
        }
    }
    if let Ok(Some(fo4)) = modsmith_core::games::detect_fo4(None) {
        push_root("Fallout 4 Data".to_owned(), PathBuf::from(fo4.data_dir));
    }
    let mut ancestor = target_nif.parent().map(Path::to_path_buf);
    for _ in 0..4 {
        let Some(dir) = ancestor else {
            break;
        };
        push_root(
            dir.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| dir.display().to_string()),
            dir.clone(),
        );
        ancestor = dir.parent().map(Path::to_path_buf);
    }
    roots
}

fn build_gui_material_resolver(
    roots: &[materials::MaterialRoot],
    extra_dirs: &[PathBuf],
    target_nif: &Path,
    ba2s: &[PathBuf],
) -> Option<AssetResolver> {
    let mut dirs: Vec<PathBuf> = roots.iter().map(|root| root.path.clone()).collect();
    for dir in extra_dirs {
        if !dirs.contains(dir) {
            dirs.push(dir.clone());
        }
    }
    let mut ancestor = target_nif.parent().map(Path::to_path_buf);
    for _ in 0..4 {
        let Some(dir) = ancestor else {
            break;
        };
        if !dirs.contains(&dir) {
            dirs.push(dir.clone());
        }
        ancestor = dir.parent().map(Path::to_path_buf);
    }
    AssetResolver::new(&dirs, ba2s).ok()
}

fn safe_plugin_name(display: &str) -> String {
    let mut base = String::new();
    for ch in display.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_') {
            base.push(ch);
        } else if !base.ends_with('_') {
            base.push('_');
        }
    }
    let base = base.trim_matches(|c| c == '.' || c == '_');
    let base = if base.is_empty() { "CraftedClothing" } else { base };
    let base: String = base.chars().take(60).collect();
    format!("{base}.esl")
}

fn collect_files_recursive(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files_recursive(root, &path, out);
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(
                rel.components()
                    .map(|component| component.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/"),
            );
        }
    }
}

fn tri_data_relative_path(output_path: &str, output_file: &str) -> String {
    let base = output_file
        .trim_end_matches(".nif")
        .trim_end_matches(".NIF");
    let normalized = output_path.trim_matches('/').replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    let rel_dir = if let Some(rest) = lower.strip_prefix("meshes/") {
        normalized[normalized.len() - rest.len()..].to_owned()
    } else if lower == "meshes" {
        String::new()
    } else {
        normalized
    };
    let rel = if rel_dir.is_empty() {
        format!("{base}.tri")
    } else {
        format!("{rel_dir}/{base}.tri")
    };
    rel.replace('/', "\\")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Workspace {
    Studio,
    Mods,
    Materials,
    Records,
}

#[derive(Clone, PartialEq, Eq)]
enum ModsConfirm {
    Purge,
    RemoveMod(String),
    DeleteProfile(String),
    ExportProfileOverwrite(PathBuf),
    ImportProfileOverwrite(PathBuf),
    ImportMo2Overwrite {
        instance: PathBuf,
        profile: Option<String>,
    },
    ImportVortexOverwrite {
        state: PathBuf,
        profile: Option<String>,
    },
}

enum ModsRow {
    Header { category: String, count: usize },
    Mod { record: Box<ModRecord>, enabled: bool, load_number: Option<usize> },
}

struct ModContextMenu {
    mod_id: String,
    x: f32,
    y: f32,
    category_submenu: bool,
}

#[derive(Clone)]
struct ModDragState {
    mod_id: String,
    mod_name: String,
    category: String,
    start_y: f32,
    pointer_x: f32,
    pointer_y: f32,
    dragging: bool,
    max_scroll: usize,
    last_scroll_at: Option<Instant>,
}

const MOD_DRAG_SCROLL_MARGIN: f32 = 56.0;
const MOD_DRAG_SCROLL_INTERVAL_MS: u64 = 45;
const NEW_MOD_CATEGORY_ENTRY: &str = "+ New category...";

/// -1 = scroll up, +1 = scroll down, 0 = not in an edge zone.
fn mod_drag_scroll_direction(pointer_y: f32, list_top: f32, state_height: f32) -> i32 {
    let top_edge = list_top + 48.0;
    let bottom_edge = (state_height - MOD_DRAG_SCROLL_MARGIN).max(top_edge + 1.0);
    if pointer_y <= top_edge {
        -1
    } else if pointer_y >= bottom_edge {
        1
    } else {
        0
    }
}

fn reorder_in_category(
    list: &[String],
    drag_id: &str,
    target_id: &str,
    after: bool,
) -> Option<Vec<String>> {
    if drag_id == target_id {
        return None;
    }
    let from = list.iter().position(|id| id == drag_id)?;
    let mut reordered = list.to_vec();
    let item = reordered.remove(from);
    let target_position = reordered.iter().position(|id| id == target_id)?;
    let insert = if after {
        target_position + 1
    } else {
        target_position
    };
    reordered.insert(insert, item);
    Some(reordered)
}

struct ProfileContextMenu {
    profile_name: String,
    x: f32,
    y: f32,
}

struct ImportCandidate {
    path: PathBuf,
    label: String,
}

struct ImportDialog {
    candidates: Vec<ImportCandidate>,
    filtered: Vec<usize>,
    selected: usize,
    scroll: usize,
    filter: String,
    message: String,
}

fn refresh_import_filter(dialog: &mut ImportDialog) {
    let query = dialog.filter.trim().to_ascii_lowercase();
    let terms: Vec<&str> = query.split_whitespace().collect();
    dialog.filtered = dialog
        .candidates
        .iter()
        .enumerate()
        .filter(|(_, candidate)| {
            let haystack = candidate.label.to_ascii_lowercase();
            terms.iter().all(|term| haystack.contains(term))
        })
        .map(|(index, _)| index)
        .collect();
    if dialog.filtered.is_empty() {
        dialog.selected = 0;
    } else {
        dialog.selected = dialog.selected.min(dialog.filtered.len() - 1);
    }
    dialog.scroll = 0;
}

fn build_import_dialog() -> ImportDialog {
    let mut dialog = ImportDialog {
        candidates: Vec::new(),
        filtered: Vec::new(),
        selected: 0,
        scroll: 0,
        filter: String::new(),
        message: String::new(),
    };
    match Store::open_default() {
        Ok(store) => {
            for (mod_name, _mod_id, relative_path, path) in
                modsmith_studio::import::discover_store_nifs(&store)
            {
                let label = format!("[{}] {}", mod_name, relative_path);
                dialog.candidates.push(ImportCandidate { path, label });
            }
            if dialog.candidates.is_empty() {
                dialog.message =
                    "no .nif files found in installed mods; you can also type a .nif path and press Enter"
                        .to_owned();
            }
        }
        Err(error) => {
            dialog.message = format!(
                "store unavailable: {error}; type a .nif path and press Enter"
            );
        }
    }
    refresh_import_filter(&mut dialog);
    dialog
}

struct ImportLayout {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    field: (f32, f32, f32, f32),
    list_top: f32,
    row_height: f32,
    max_rows: usize,
    import: (f32, f32, f32, f32),
    cancel: (f32, f32, f32, f32),
}

fn import_layout(state_width: f32, state_height: f32) -> ImportLayout {
    let width = (state_width - 70.0)
        .clamp(420.0, 860.0)
        .min((state_width - 12.0).max(300.0));
    let height = (state_height - 60.0)
        .clamp(360.0, 680.0)
        .min((state_height - 12.0).max(260.0));
    let x = ((state_width - width) * 0.5).max(0.0);
    let y = ((state_height - height) * 0.5).max(0.0);
    let field = (x + 16.0, y + 66.0, width - 32.0, 24.0);
    let list_top = y + 106.0;
    let row_height = 20.0;
    let max_rows = (((y + height - 84.0 - list_top) / row_height)
        .floor()
        .max(1.0)) as usize;
    let button_y = y + height - 40.0;
    let cancel = (x + width - 16.0 - 78.0, button_y, 78.0, 24.0);
    let import = (cancel.0 - 8.0 - 92.0, button_y, 92.0, 24.0);
    ImportLayout {
        x,
        y,
        width,
        height,
        field,
        list_top,
        row_height,
        max_rows,
        import,
        cancel,
    }
}

#[derive(Clone)]
struct SetEntry {
    name: String,
    folder: String,
    shapes: usize,
    is_body: bool,
}

struct SetDialog {
    entries: Vec<SetEntry>,
    order: Vec<usize>,
    filtered: Vec<usize>,
    selected: usize,
    scroll: usize,
    filter: String,
    message: String,
}

fn set_is_body(name: &str, folder: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let folder = folder.to_ascii_lowercase();
    name.contains("body")
        || name.contains("nevernude")
        || name.contains("nude")
        || folder == "cbbe"
}

fn refresh_set_filter(dialog: &mut SetDialog) {
    let query = dialog.filter.trim().to_ascii_lowercase();
    let terms: Vec<&str> = query.split_whitespace().collect();
    let previous = dialog
        .filtered
        .get(dialog.selected)
        .and_then(|index| dialog.entries.get(*index))
        .map(|entry| entry.name.clone());
    dialog.filtered = dialog
        .order
        .iter()
        .copied()
        .filter(|index| {
            let Some(entry) = dialog.entries.get(*index) else {
                return false;
            };
            let haystack = format!(
                "{} {} {}",
                entry.name,
                entry.folder,
                if entry.is_body { "body" } else { "outfit" }
            )
            .to_ascii_lowercase();
            terms.iter().all(|term| haystack.contains(term))
        })
        .collect();
    if let Some(previous) = previous
        && let Some(position) = dialog.filtered.iter().position(|index| {
            dialog
                .entries
                .get(*index)
                .is_some_and(|entry| entry.name.eq_ignore_ascii_case(&previous))
        })
    {
        dialog.selected = position;
    } else {
        dialog.selected = dialog.selected.min(dialog.filtered.len().saturating_sub(1));
    }
    dialog.scroll = 0;
}

struct PresetDialog {
    order: Vec<usize>,
    filtered: Vec<usize>,
    selected: usize,
    scroll: usize,
    filter: String,
    message: String,
}

fn refresh_preset_filter(dialog: &mut PresetDialog, presets: &[slider::Preset]) {
    let query = dialog.filter.trim().to_ascii_lowercase();
    let terms: Vec<&str> = query.split_whitespace().collect();
    let previous = dialog
        .filtered
        .get(dialog.selected)
        .copied();
    dialog.filtered = dialog
        .order
        .iter()
        .copied()
        .filter(|index| {
            let Some(preset) = presets.get(*index) else {
                return false;
            };
            let haystack = format!("{} {}", preset.set, preset.name).to_ascii_lowercase();
            terms.iter().all(|term| haystack.contains(term))
        })
        .collect();
    if let Some(previous) = previous
        && let Some(position) = dialog.filtered.iter().position(|index| *index == previous)
    {
        dialog.selected = position;
        return;
    }
    if dialog.filtered.is_empty() {
        dialog.selected = 0;
    } else {
        dialog.selected = dialog.selected.min(dialog.filtered.len() - 1);
    }
    dialog.scroll = 0;
}

fn unique_preset_destination(dest_dir: &Path, base_name: &str) -> PathBuf {
    let stem = if base_name.to_ascii_lowercase().ends_with(".xml") {
        &base_name[..base_name.len() - 4]
    } else {
        base_name
    };
    let mut dest = dest_dir.join(base_name);
    let mut counter = 2usize;
    while dest.exists() {
        dest = dest_dir.join(format!("{stem}_{counter}.xml"));
        counter += 1;
    }
    dest
}

struct PresetLayout {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    field: (f32, f32, f32, f32),
    list_top: f32,
    row_height: f32,
    max_rows: usize,
    browse: (f32, f32, f32, f32),
    load: (f32, f32, f32, f32),
    cancel: (f32, f32, f32, f32),
}

fn preset_layout(state_width: f32, state_height: f32) -> PresetLayout {
    let width = (state_width - 70.0)
        .clamp(420.0, 860.0)
        .min((state_width - 12.0).max(300.0));
    let height = (state_height - 60.0)
        .clamp(360.0, 680.0)
        .min((state_height - 12.0).max(260.0));
    let x = ((state_width - width) * 0.5).max(0.0);
    let y = ((state_height - height) * 0.5).max(0.0);
    let field = (x + 16.0, y + 66.0, width - 32.0, 24.0);
    let list_top = y + 106.0;
    let row_height = 20.0;
    let max_rows = (((y + height - 84.0 - list_top) / row_height)
        .floor()
        .max(1.0)) as usize;
    let button_y = y + height - 40.0;
    let gap = 8.0;
    let button_width = ((width - 32.0 - 2.0 * gap) / 3.0).max(60.0);
    let browse = (x + 16.0, button_y, button_width, 24.0);
    let load = (
        x + 16.0 + button_width + gap,
        button_y,
        button_width,
        24.0,
    );
    let cancel = (
        x + 16.0 + 2.0 * (button_width + gap),
        button_y,
        button_width,
        24.0,
    );
    PresetLayout {
        x,
        y,
        width,
        height,
        field,
        list_top,
        row_height,
        max_rows,
        browse,
        load,
        cancel,
    }
}

#[derive(Clone)]
struct NexusFileCandidate {
    file_id: u64,
    label: String,
}

struct NexusDownloadDialog {
    input: String,
    files: Vec<NexusFileCandidate>,
    selected: usize,
    scroll: usize,
    message: String,
}

enum NexusUiResult {
    Files(Vec<NexusFileCandidate>),
    Installed(String),
}

fn parse_nexus_mod_input(raw: &str) -> Option<(String, u64, Option<u64>)> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() || trimmed.starts_with("nxm://") {
        return None;
    }
    let mut domain = None;
    let mut mod_id = None;
    let mut file_id = None;
    if let Some(rest) = trimmed
        .strip_prefix("https://www.nexusmods.com/")
        .or_else(|| trimmed.strip_prefix("http://www.nexusmods.com/"))
        .or_else(|| trimmed.strip_prefix("https://nexusmods.com/"))
        .or_else(|| trimmed.strip_prefix("http://nexusmods.com/"))
    {
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let segments: Vec<&str> = path.split('/').filter(|segment| !segment.is_empty()).collect();
        if segments.len() >= 3 && segments[1].eq_ignore_ascii_case("mods") {
            domain = Some(segments[0].to_ascii_lowercase());
            mod_id = segments[2].parse().ok();
        }
        for pair in query.split('&') {
            if let Some((key, value)) = pair.split_once('=')
                && key.eq_ignore_ascii_case("file_id")
            {
                file_id = value.parse().ok();
            }
        }
    } else {
        let parts: Vec<&str> = if trimmed.contains(':') {
            trimmed.split(':').collect()
        } else {
            trimmed.split_whitespace().collect()
        };
        if parts.len() >= 2 {
            domain = Some(parts[0].to_ascii_lowercase());
            mod_id = parts[1].parse().ok();
            if parts.len() >= 3 {
                file_id = parts[2].parse().ok();
            }
        }
    }
    let domain = domain?;
    if !domain
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return None;
    }
    Some((domain, mod_id?, file_id))
}

struct NexusLayout {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    field: (f32, f32, f32, f32),
    list_top: f32,
    row_height: f32,
    max_rows: usize,
    fetch: (f32, f32, f32, f32),
    download: (f32, f32, f32, f32),
    cancel: (f32, f32, f32, f32),
}

fn nexus_layout(state_width: f32, state_height: f32) -> NexusLayout {
    let width = (state_width - 70.0)
        .clamp(420.0, 860.0)
        .min((state_width - 12.0).max(300.0));
    let height = (state_height - 60.0)
        .clamp(360.0, 680.0)
        .min((state_height - 12.0).max(260.0));
    let x = ((state_width - width) * 0.5).max(0.0);
    let y = ((state_height - height) * 0.5).max(0.0);
    let field = (x + 16.0, y + 66.0, width - 32.0, 24.0);
    let list_top = y + 106.0;
    let row_height = 20.0;
    let max_rows = (((y + height - 84.0 - list_top) / row_height)
        .floor()
        .max(1.0)) as usize;
    let button_y = y + height - 40.0;
    let gap = 8.0;
    let button_width = ((width - 32.0 - 2.0 * gap) / 3.0).max(60.0);
    let fetch = (x + 16.0, button_y, button_width, 24.0);
    let download = (
        x + 16.0 + button_width + gap,
        button_y,
        button_width,
        24.0,
    );
    let cancel = (
        x + 16.0 + 2.0 * (button_width + gap),
        button_y,
        button_width,
        24.0,
    );
    NexusLayout {
        x,
        y,
        width,
        height,
        field,
        list_top,
        row_height,
        max_rows,
        fetch,
        download,
        cancel,
    }
}

struct CollectionsLayout {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    field: (f32, f32, f32, f32),
    optional: (f32, f32, f32, f32),
    install: (f32, f32, f32, f32),
    actions: [(f32, f32, f32, f32); 5],
    warning_rect: Option<(f32, f32, f32, f32)>,
    warning_rows: usize,
    downloads_header_y: f32,
    list_top: f32,
    row_height: f32,
    max_rows: usize,
}

fn collections_layout(
    state_width: f32,
    state_height: f32,
    warning_count: usize,
) -> CollectionsLayout {
    let width = (state_width - 70.0)
        .clamp(320.0, 860.0)
        .min((state_width - 12.0).max(240.0));
    let height = (state_height - 60.0)
        .clamp(300.0, 620.0)
        .min((state_height - 12.0).max(240.0));
    let x = ((state_width - width) * 0.5).max(0.0);
    let y = ((state_height - height) * 0.5).max(0.0);
    let field_y = y + 134.0;
    let button_width = 78.0;
    let optional_width = 110.0;
    let field_width = (width - 32.0 - optional_width - button_width - 20.0).max(50.0);
    let field = (x + 16.0, field_y, field_width, 24.0);
    let optional = (
        field.0 + field.2 + 8.0,
        field_y,
        optional_width,
        24.0,
    );
    let install = (
        x + width - 16.0 - button_width,
        field_y,
        button_width,
        24.0,
    );
    let gap = 6.0;
    let action_width = ((width - 32.0 - 4.0 * gap) / 5.0).max(36.0);
    let action_y = y + height - 42.0;
    let actions = [
        (x + 16.0, action_y, action_width, 24.0),
        (x + 16.0 + action_width + gap, action_y, action_width, 24.0),
        (x + 16.0 + 2.0 * (action_width + gap), action_y, action_width, 24.0),
        (x + 16.0 + 3.0 * (action_width + gap), action_y, action_width, 24.0),
        (x + 16.0 + 4.0 * (action_width + gap), action_y, action_width, 24.0),
    ];
    let warning_rows = warning_count.min(3);
    let warning_rect = if warning_count > 0 {
        Some((
            x + 16.0,
            y + 182.0,
            width - 32.0,
            20.0 + warning_rows as f32 * 15.0,
        ))
    } else {
        None
    };
    let downloads_header_y = warning_rect
        .map(|rect| rect.1 + rect.3 + 8.0)
        .unwrap_or(y + 190.0);
    let list_top = downloads_header_y + 18.0;
    let row_height = 20.0;
    let max_rows = (((y + height - 48.0 - list_top) / row_height)
        .floor()
        .max(1.0)) as usize;
    CollectionsLayout {
        x,
        y,
        width,
        height,
        field,
        optional,
        install,
        actions,
        warning_rect,
        warning_rows,
        downloads_header_y,
        list_top,
        row_height,
        max_rows,
    }
}

#[derive(Clone)]
struct CollectionToolsDialog {
    profile: String,
    tools: Vec<collections::CollectionToolStatus>,
    selected: usize,
    confirm: bool,
    busy: bool,
    message: String,
    warnings: Vec<String>,
}

struct CollectionToolsLayout {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    list_top: f32,
    row_height: f32,
    max_rows: usize,
    details_top: f32,
    run: (f32, f32, f32, f32),
    cancel: (f32, f32, f32, f32),
}

fn collection_tools_layout(state_width: f32, state_height: f32) -> CollectionToolsLayout {
    let width = (state_width - 140.0)
        .clamp(360.0, 720.0)
        .min((state_width - 12.0).max(280.0));
    let height = (state_height - 100.0)
        .clamp(280.0, 520.0)
        .min((state_height - 12.0).max(220.0));
    let x = ((state_width - width) * 0.5).max(0.0);
    let y = ((state_height - height) * 0.5).max(0.0);
    let list_top = y + 62.0;
    let row_height = 21.0;
    let max_rows = (((height - 190.0) / row_height).floor().max(2.0)) as usize;
    let details_top = list_top + max_rows as f32 * row_height + 6.0;
    let button_y = y + height - 42.0;
    let cancel = (x + width - 16.0 - 182.0, button_y, 82.0, 24.0);
    let run = (x + width - 16.0 - 92.0, button_y, 92.0, 24.0);
    CollectionToolsLayout {
        x,
        y,
        width,
        height,
        list_top,
        row_height,
        max_rows,
        details_top,
        run,
        cancel,
    }
}

fn collection_tool_run_message(report: &collections::CollectionToolRunReport) -> String {
    let mut message = if report.detached {
        format!(
            "started '{}' detached (pid {}) [{}]",
            report.name,
            report
                .pid
                .map(|pid| pid.to_string())
                .unwrap_or_else(|| "?".to_owned()),
            report.runner
        )
    } else {
        format!(
            "tool '{}' {} (exit {}) [{}]",
            report.name,
            if report.success { "succeeded" } else { "failed" },
            report
                .exit_code
                .map(|code| code.to_string())
                .unwrap_or_else(|| "signal".to_owned()),
            report.runner
        )
    };
    if !report.success && !report.detached {
        let output = report.output.trim();
        if !output.is_empty() {
            let tail: String = output
                .chars()
                .skip(output.chars().count().saturating_sub(240))
                .collect();
            message.push_str(": ");
            message.push_str(&tail);
        }
    }
    message
}

#[derive(Clone)]
struct GameManagerRow {
    id: String,
    name: String,
    managed: bool,
    deploy_supported: bool,
    configured_path: Option<String>,
    install_dir: Option<String>,
    install_source: Option<String>,
    prefix_dir: Option<String>,
}

#[derive(Clone)]
struct GamesDialog {
    selected: usize,
    rows: Vec<GameManagerRow>,
    message: String,
}

struct GamesDialogLayout {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    list_top: f32,
    row_height: f32,
    max_rows: usize,
    actions: [(f32, f32, f32, f32); 4],
}

fn games_dialog_layout(state_width: f32, state_height: f32) -> GamesDialogLayout {
    let width = (state_width - 120.0)
        .clamp(500.0, 820.0)
        .min((state_width - 12.0).max(300.0));
    let height = (state_height - 120.0)
        .clamp(300.0, 360.0)
        .min((state_height - 12.0).max(240.0));
    let x = ((state_width - width) * 0.5).max(0.0);
    let y = ((state_height - height) * 0.5).max(0.0);
    let list_top = y + 68.0;
    let row_height = 54.0;
    let max_rows = 3;
    let gap = 6.0;
    let action_width = ((width - 32.0 - 3.0 * gap) / 4.0).max(40.0);
    let action_y = y + height - 42.0;
    let actions = [
        (x + 16.0, action_y, action_width, 24.0),
        (x + 16.0 + action_width + gap, action_y, action_width, 24.0),
        (x + 16.0 + 2.0 * (action_width + gap), action_y, action_width, 24.0),
        (x + 16.0 + 3.0 * (action_width + gap), action_y, action_width, 24.0),
    ];
    GamesDialogLayout {
        x,
        y,
        width,
        height,
        list_top,
        row_height,
        max_rows,
        actions,
    }
}

fn dialog_close_button_rect(
    panel_x: f32,
    panel_y: f32,
    panel_width: f32,
    panel_height: f32,
) -> (f32, f32, f32, f32) {
    let width = 28.0f32.min((panel_width - 12.0).max(16.0));
    let height = 22.0f32.min((panel_height - 8.0).max(14.0));
    (panel_x + panel_width - width - 8.0, panel_y + 6.0, width, height)
}

fn hit_rect(x: f32, y: f32, rect: (f32, f32, f32, f32)) -> bool {
    x >= rect.0 && x <= rect.0 + rect.2 && y >= rect.1 && y <= rect.1 + rect.3
}

fn read_clipboard_text() -> Result<String, String> {
    let candidates: [(&str, &[&str]); 3] = [
        ("wl-paste", &["--no-newline"]),
        ("xclip", &["-selection", "clipboard", "-o"]),
        ("xsel", &["--clipboard", "--output"]),
    ];
    let mut tried = Vec::new();
    for (program, args) in candidates {
        match std::process::Command::new(program).args(args).output() {
            Ok(output) if output.status.success() => {
                let text = String::from_utf8_lossy(&output.stdout).into_owned();
                if !text.is_empty() {
                    return Ok(text);
                }
                tried.push(format!("{program}: empty"));
            }
            Ok(output) => tried.push(format!("{program}: exit {}", output.status)),
            Err(error) => tried.push(format!("{program}: {error}")),
        }
    }
    Err(format!(
        "clipboard paste unavailable ({}); type the URL or install wl-clipboard",
        tried.join(", ")
    ))
}

fn collection_slug_from_input(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if let Some((_, rest)) = trimmed.split_once("/collections/") {
        rest.split(['/', '?', '#']).next().unwrap_or("")
    } else if let Some(rest) = trimmed.strip_prefix("nxm://") {
        let mut segments = rest.split('/');
        let _domain = segments.next()?;
        let kind = segments.next()?;
        if !kind.eq_ignore_ascii_case("collections") {
            return None;
        }
        segments.next()?
    } else {
        trimmed
    };
    if !candidate.is_empty()
        && candidate
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        Some(candidate.to_owned())
    } else {
        None
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.0} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

fn mod_search_matches(
    query: &str,
    name: &str,
    id: &str,
    category: &str,
    nexus_category: &str,
    nexus_file_name: &str,
) -> bool {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return true;
    }
    let haystack = format!(
        "{} {} {} {} {}",
        name, id, category, nexus_category, nexus_file_name
    )
    .to_ascii_lowercase();
    query.split_whitespace().all(|term| haystack.contains(term))
}

fn mod_checkbox_hit(x: f32, mods_panel: f32) -> bool {
    x >= mods_panel + 48.0 && x <= mods_panel + 86.0
}

struct FomodDialog {
    mod_id: String,
    mod_name: String,
    module_name: String,
    steps: Vec<FomodStep>,
    /// `selected[step][group][option]`
    selected: Vec<Vec<Vec<bool>>>,
    cursor: usize,
    scroll: usize,
    message: String,
}

enum FomodRow {
    Step(String),
    Group(String),
    Option {
        flat: usize,
        label: String,
        selected: bool,
        toggleable: bool,
    },
}

fn fomod_dialog_options(dialog: &FomodDialog) -> usize {
    dialog.steps.iter().map(|step| {
        step.groups
            .iter()
            .map(|group| group.options.len())
            .sum::<usize>()
    }).sum()
}

fn fomod_rows(dialog: &FomodDialog) -> Vec<FomodRow> {
    let mut rows = Vec::new();
    let mut flat = 0usize;
    for (step_index, step) in dialog.steps.iter().enumerate() {
        if step.groups.is_empty() {
            continue;
        }
        rows.push(FomodRow::Step(format!("STEP: {}", step.name)));
        for (group_index, group) in step.groups.iter().enumerate() {
            rows.push(FomodRow::Group(format!(
                "{}  [{}]",
                group.name, group.kind
            )));
            let select_all = group.kind.eq_ignore_ascii_case("selectall");
            for (option_index, option) in group.options.iter().enumerate() {
                let selected = dialog
                    .selected
                    .get(step_index)
                    .and_then(|groups| groups.get(group_index))
                    .and_then(|options| options.get(option_index))
                    .copied()
                    .unwrap_or(false);
                let description = option
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(|text| format!(" - {text}"))
                    .unwrap_or_default();
                rows.push(FomodRow::Option {
                    flat,
                    label: format!("[{}] {}{}", if selected { "x" } else { " " }, option.name, description),
                    selected,
                    toggleable: !select_all,
                });
                flat += 1;
            }
        }
    }
    rows
}

fn fomod_toggle_selected(dialog: &mut FomodDialog, flat: usize) {
    let mut remaining = flat;
    for (step_index, step) in dialog.steps.iter().enumerate() {
        for (group_index, group) in step.groups.iter().enumerate() {
            let count = group.options.len();
            if remaining >= count {
                remaining -= count;
                continue;
            }
            let option_index = remaining;
            let kind = group.kind.to_ascii_lowercase();
            if kind == "selectall" {
                return;
            }
            let Some(options) = dialog
                .selected
                .get_mut(step_index)
                .and_then(|groups| groups.get_mut(group_index))
            else {
                return;
            };
            if kind == "selectexactlyone" {
                for (index, value) in options.iter_mut().enumerate() {
                    *value = index == option_index;
                }
            } else {
                let selected_count = options.iter().filter(|selected| **selected).count();
                let Some(value) = options.get_mut(option_index) else {
                    return;
                };
                if *value && kind == "selectatleastone" && selected_count <= 1 {
                    return;
                }
                *value = !*value;
            }
            return;
        }
    }
}

struct FomodLayout {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    list_top: f32,
    row_height: f32,
    max_rows: usize,
    apply: (f32, f32, f32, f32),
    cancel: (f32, f32, f32, f32),
}

fn fomod_layout(state_width: f32, state_height: f32) -> FomodLayout {
    let width = (state_width - 70.0)
        .clamp(420.0, 860.0)
        .min((state_width - 12.0).max(300.0));
    let height = (state_height - 60.0)
        .clamp(360.0, 680.0)
        .min((state_height - 12.0).max(260.0));
    let x = ((state_width - width) * 0.5).max(0.0);
    let y = ((state_height - height) * 0.5).max(0.0);
    let list_top = y + 86.0;
    let row_height = 20.0;
    let max_rows = (((y + height - 100.0 - list_top) / row_height)
        .floor()
        .max(1.0)) as usize;
    let button_y = y + height - 40.0;
    let cancel = (x + width - 16.0 - 78.0, button_y, 78.0, 24.0);
    let apply = (
        cancel.0 - 8.0 - 92.0,
        button_y,
        92.0,
        24.0,
    );
    FomodLayout {
        x,
        y,
        width,
        height,
        list_top,
        row_height,
        max_rows,
        apply,
        cancel,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Sliders,
    Weights,
    Edit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditTool {
    Select,
    Move,
    Inflate,
    Deflate,
    Smooth,
    Lasso,
    Brush,
    Flatten,
    Pinch,
}

impl EditTool {
    fn label(self) -> &'static str {
        match self {
            EditTool::Select => "SELECT",
            EditTool::Move => "MOVE",
            EditTool::Inflate => "INFLATE",
            EditTool::Deflate => "DEFLATE",
            EditTool::Smooth => "SMOOTH",
            EditTool::Lasso => "LASSO",
            EditTool::Brush => "BRUSH",
            EditTool::Flatten => "FLATTEN",
            EditTool::Pinch => "PINCH",
        }
    }
}

struct EditAction {
    shape: String,
    offsets: Vec<(u16, glam::Vec3)>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MeshVertex {
    position: [f32; 3],
    normal: [f32; 3],
    weight: f32,
    uv: [f32; 2],
    textured: f32,
}

struct TexturePixels {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

struct LoadedTexture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    has_alpha: bool,
    normal: Option<TexturePixels>,
    specular: Option<TexturePixels>,
}

fn texture_has_cutout_alpha(rgba: &[u8]) -> bool {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| pixel[3] < 128)
}

#[derive(Debug, Clone, Copy)]
struct MeshDrawRange {
    first_index: u32,
    index_count: u32,
    texture: Option<usize>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct UiVertex {
    position: [f32; 2],
    color: [f32; 3],
    uv: [f32; 2],
    kind: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    mvp: [[f32; 4]; 4],
    model: [[f32; 4]; 4],
}

struct UiBuilder<'a> {
    vertices: Vec<UiVertex>,
    font: &'a FontAtlas,
    font_scale: f32,
}

impl<'a> UiBuilder<'a> {
    fn new(font: &'a FontAtlas) -> Self {
        Self {
            vertices: Vec::with_capacity(65536),
            font,
            font_scale: 1.0,
        }
    }

    fn ndc(x: f32, y: f32, width: f32, height: f32) -> [f32; 2] {
        [(x / width) * 2.0 - 1.0, 1.0 - (y / height) * 2.0]
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 3], screen: (f32, f32)) {
        let white = [
            0.5 / self.font.width as f32,
            0.5 / self.font.height as f32,
        ];
        let x0 = x;
        let y0 = y;
        let x1 = x + w;
        let y1 = y + h;
        let a = Self::ndc(x0, y0, screen.0, screen.1);
        let b = Self::ndc(x1, y0, screen.0, screen.1);
        let c = Self::ndc(x1, y1, screen.0, screen.1);
        let d = Self::ndc(x0, y1, screen.0, screen.1);
        for pos in [a, b, c, a, c, d] {
            self.vertices.push(UiVertex {
                position: pos,
                color,
                uv: white,
                kind: 0.0,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn quad_kind(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        uv: [f32; 4],
        color: [f32; 3],
        screen: (f32, f32),
        kind: f32,
    ) {
        let a = Self::ndc(x0, y0, screen.0, screen.1);
        let b = Self::ndc(x1, y0, screen.0, screen.1);
        let c = Self::ndc(x1, y1, screen.0, screen.1);
        let d = Self::ndc(x0, y1, screen.0, screen.1);
        let uvs = [
            [uv[0], uv[1]],
            [uv[2], uv[1]],
            [uv[2], uv[3]],
            [uv[0], uv[1]],
            [uv[2], uv[3]],
            [uv[0], uv[3]],
        ];
        for (pos, tex) in [a, b, c, a, c, d].into_iter().zip(uvs) {
            self.vertices.push(UiVertex {
                position: pos,
                color,
                uv: tex,
                kind,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn quad(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, uv: [f32; 4], color: [f32; 3], screen: (f32, f32)) {
        self.quad_kind(x0, y0, x1, y1, uv, color, screen, 0.0);
    }

    /// Draw the embedded RGBA brand logo from the UI logo texture.
    fn logo(&mut self, x: f32, y: f32, w: f32, h: f32, screen: (f32, f32)) {
        self.quad_kind(
            x,
            y,
            x + w,
            y + h,
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
            screen,
            1.0,
        );
    }

    /// Draw a thin 2D line segment in screen pixels (used for selection outlines).
    #[allow(clippy::too_many_arguments)]
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, color: [f32; 3], screen: (f32, f32)) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let length = (dx * dx + dy * dy).sqrt();
        if length < 1e-4 {
            return;
        }
        let nx = -dy / length * thickness * 0.5;
        let ny = dx / length * thickness * 0.5;
        let a = Self::ndc(x0 + nx, y0 + ny, screen.0, screen.1);
        let b = Self::ndc(x1 + nx, y1 + ny, screen.0, screen.1);
        let c = Self::ndc(x1 - nx, y1 - ny, screen.0, screen.1);
        let d = Self::ndc(x0 - nx, y0 - ny, screen.0, screen.1);
        let white = [
            0.5 / self.font.width as f32,
            0.5 / self.font.height as f32,
        ];
        for pos in [a, b, c, a, c, d] {
            self.vertices.push(UiVertex {
                position: pos,
                color,
                uv: white,
                kind: 0.0,
            });
        }
    }

    fn char_advance(&self, ch: char, scale: f32) -> f32 {
        let size_px = (scale * self.font_scale * 12.0).max(6.0);
        let factor = size_px / BASE_PX;
        self.font
            .glyph(ch)
            .map(|glyph| glyph.advance * factor)
            .unwrap_or(0.0)
    }

    fn text_width(&self, text: &str, scale: f32) -> f32 {
        text.chars().map(|ch| self.char_advance(ch, scale)).sum()
    }

    /// Fit text to a pixel width, appending `...` when truncated.
    fn fit_text(&self, text: &str, max_width: f32, scale: f32) -> String {
        if self.text_width(text, scale) <= max_width {
            return text.to_owned();
        }
        let suffix = "...";
        let suffix_width = self.text_width(suffix, scale);
        let mut out = String::new();
        let mut width = 0.0;
        for ch in text.chars() {
            let advance = self.char_advance(ch, scale);
            if width + advance + suffix_width > max_width {
                break;
            }
            out.push(ch);
            width += advance;
        }
        out.push_str(suffix);
        out
    }

    /// Wrap a line to a pixel width at word boundaries (hard-break long words),
    /// preserving the leading indentation and indenting continuation lines.
    fn wrap_text(&self, text: &str, max_width: f32, scale: f32) -> Vec<String> {
        if text.is_empty() {
            return vec![String::new()];
        }
        let leading = text.chars().take_while(|ch| *ch == ' ').count();
        let content: Vec<char> = text.chars().skip(leading).collect();
        if content.is_empty() {
            return vec![text.to_owned()];
        }
        let mut out = Vec::new();
        let mut start = 0usize;
        let mut first = true;
        while start < content.len() {
            let indent = if first {
                leading
            } else {
                (leading + 2).min(24)
            };
            let prefix = " ".repeat(indent);
            let prefix_width = self.text_width(&prefix, scale);
            let available = (max_width - prefix_width).max(24.0);
            let mut end = start;
            let mut width = 0.0;
            while end < content.len() {
                let advance = self.char_advance(content[end], scale);
                if width + advance > available && end > start {
                    break;
                }
                width += advance;
                end += 1;
            }
            if end < content.len()
                && let Some(split) = (start..end).rev().find(|&i| content[i].is_whitespace())
                && split > start
            {
                end = split;
            }
            let mut trimmed_end = end;
            while trimmed_end > start && content[trimmed_end - 1].is_whitespace() {
                trimmed_end -= 1;
            }
            let segment: String = content[start..trimmed_end].iter().collect();
            out.push(format!("{prefix}{segment}"));
            start = end;
            while start < content.len() && content[start].is_whitespace() {
                start += 1;
            }
            first = false;
        }
        out
    }

    /// Draw text; `scale` is converted to a pixel size (1.4 ~ 17 px).
    fn text(&mut self, text: &str, x: f32, y: f32, scale: f32, color: [f32; 3], screen: (f32, f32)) {
        let size_px = (scale * self.font_scale * 12.0).max(6.0);
        let factor = size_px / BASE_PX;
        let mut cursor = x;
        for ch in text.chars() {
            let Some(glyph) = self.font.glyph(ch) else {
                continue;
            };
            if glyph.width > 0.0 && glyph.height > 0.0 {
                let gx0 = cursor + glyph.left * factor;
                let gy0 = y + glyph.top * factor;
                let gx1 = gx0 + glyph.width * factor;
                let gy1 = gy0 + glyph.height * factor;
                self.quad(gx0, gy0, gx1, gy1, glyph.uv, color, screen);
            }
            cursor += glyph.advance * factor;
        }
    }
}

struct GpuMesh {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    bind_group_layout: wgpu::BindGroupLayout,
    preview_sampler: wgpu::Sampler,
    uniform_buffer: wgpu::Buffer,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    texture_bind_groups: Vec<wgpu::BindGroup>,
    _texture_objects: Vec<wgpu::Texture>,
    _texture_views: Vec<wgpu::TextureView>,
}

struct GpuUi {
    pipeline: wgpu::RenderPipeline,
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    mesh: GpuMesh,
    ui: GpuUi,
}

const MESH_SHADER: &str = r#"
struct Uniforms { mvp: mat4x4<f32>, model: mat4x4<f32> };
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var diffuse_tex: texture_2d<f32>;
@group(0) @binding(2) var normal_tex: texture_2d<f32>;
@group(0) @binding(3) var spec_tex: texture_2d<f32>;
@group(0) @binding(4) var diffuse_sampler: sampler;
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) weight: f32,
    @location(2) uv: vec2<f32>,
    @location(3) textured: f32,
    @location(4) world_pos: vec3<f32>,
};
@vertex fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) weight: f32,
    @location(3) uv: vec2<f32>,
    @location(4) textured: f32,
) -> VsOut {
    var out: VsOut;
    out.clip = u.mvp * vec4<f32>(position, 1.0);
    out.normal = (u.model * vec4<f32>(normal, 0.0)).xyz;
    out.weight = weight;
    out.uv = uv;
    out.textured = textured;
    out.world_pos = (u.model * vec4<f32>(position, 1.0)).xyz;
    return out;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let sampled_rgba = textureSample(diffuse_tex, diffuse_sampler, in.uv);
    let normal_sample = textureSample(normal_tex, diffuse_sampler, in.uv).rgb * 2.0 - vec3<f32>(1.0);
    let specular_sample = textureSample(spec_tex, diffuse_sampler, in.uv).rgb;
    if in.textured > 1.5 && sampled_rgba.a < 0.5 {
        discard;
    }
    let n_geom = normalize(in.normal);
    let dp1 = dpdx(in.world_pos);
    let dp2 = dpdy(in.world_pos);
    let uv1 = dpdx(in.uv);
    let uv2 = dpdy(in.uv);
    let dp2perp = cross(dp2, n_geom);
    let dp1perp = cross(n_geom, dp1);
    let t = dp2perp * uv1.x + dp1perp * uv2.x;
    let b = dp2perp * uv1.y + dp1perp * uv2.y;
    let invmax = inverseSqrt(max(max(dot(t, t), dot(b, b)), 1e-8));
    let tangent = t * invmax;
    let bitangent = b * invmax;
    // Keep tangent-space normals subtle; FO4 smooth-spec maps are not a
    // physically based glossiness channel and strong highlights make skin
    // and cloth look wet/plastic in the preview.
    let n = normalize(tangent * normal_sample.x * 0.6 + bitangent * normal_sample.y * 0.6 + n_geom * normal_sample.z);
    let light = normalize(vec3<f32>(0.35, 0.65, 1.0));
    let diffuse = max(dot(n, light), 0.0);
    let rim = pow(1.0 - abs(n.z), 2.0);
    let sampled = sampled_rgba.rgb;
    let base = mix(vec3<f32>(0.32, 0.60, 0.70), sampled, step(0.5, in.textured));
    let view_dir = vec3<f32>(0.0, 0.0, 1.0);
    let half_vec = normalize(light + view_dir);
    let spec_power = pow(max(dot(n, half_vec), 0.0), 64.0);
    // FO4 specular maps are usually mostly flat white/blue in unused channels;
    // only the red-channel mask gives a reliable, very light sheen here.
    let spec_intensity = clamp(specular_sample.r, 0.0, 0.35);
    let shaded = base * (0.34 + 0.66 * diffuse)
        + vec3<f32>(0.95, 0.48, 0.18) * rim * 0.10
        + vec3<f32>(1.0, 0.97, 0.92) * spec_power * spec_intensity * 0.10;
    let w = clamp(in.weight, 0.0, 1.0);
    let color = mix(shaded, vec3<f32>(0.95, 0.22, 0.10), w * 0.85);
    return vec4<f32>(color, 1.0);
}
"#;

const UI_SHADER: &str = r#"
struct VsIn {
    @location(0) position: vec2<f32>,
    @location(1) color: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) kind: f32,
};
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) kind: f32,
};
@group(0) @binding(0) var font_tex: texture_2d<f32>;
@group(0) @binding(1) var font_sampler: sampler;
@group(0) @binding(2) var logo_tex: texture_2d<f32>;
@group(0) @binding(3) var logo_sampler: sampler;
@vertex fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = vec4<f32>(in.position, 0.0, 1.0);
    out.color = in.color;
    out.uv = in.uv;
    out.kind = in.kind;
    return out;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let coverage = textureSample(font_tex, font_sampler, in.uv).r;
    let logo = textureSample(logo_tex, logo_sampler, in.uv);
    let font_rgba = vec4<f32>(in.color, coverage);
    let logo_rgba = vec4<f32>(logo.rgb * in.color, logo.a);
    return mix(font_rgba, logo_rgba, step(0.5, in.kind));
}
"#;

const LOGO_PNG: &[u8] = include_bytes!("../../../../assets/modsmith-logo-128.png");

fn load_logo_rgba() -> (u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::Cursor::new(LOGO_PNG));
    let mut reader = decoder
        .read_info()
        .expect("embedded ModSmith logo PNG must be valid");
    let buffer_size = reader
        .output_buffer_size()
        .expect("embedded ModSmith logo PNG must have a known size");
    let mut buffer = vec![0u8; buffer_size];
    let info = reader
        .next_frame(&mut buffer)
        .expect("embedded ModSmith logo PNG must decode");
    let bytes = &buffer[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => bytes
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
            .collect(),
        other => panic!("embedded ModSmith logo must be RGBA or RGB, got {other:?}"),
    };
    (info.width, info.height, rgba)
}

fn depth_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("studio depth"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn create_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    width: u32,
    height: u32,
    pixels: &[u8],
    srgb: bool,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: if srgb {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        },
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&Default::default());
    (texture, view)
}

fn create_texture_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    uniform_buffer: &wgpu::Buffer,
    sampler: &wgpu::Sampler,
    loaded: Option<&LoadedTexture>,
) -> (wgpu::Texture, wgpu::TextureView, wgpu::BindGroup) {
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const NEUTRAL_NORMAL: [u8; 4] = [128, 128, 255, 255];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    let (diff_w, diff_h, diff_pixels, diff_srgb): (u32, u32, &[u8], bool) = match loaded {
        Some(tex) => (tex.width, tex.height, &tex.rgba, true),
        None => (1, 1, &WHITE, false),
    };
    let (norm_w, norm_h, norm_pixels): (u32, u32, &[u8]) =
        match loaded.and_then(|tex| tex.normal.as_ref()) {
            Some(tex) => (tex.width, tex.height, &tex.rgba),
            None => (1, 1, &NEUTRAL_NORMAL),
        };
    let (spec_w, spec_h, spec_pixels): (u32, u32, &[u8]) =
        match loaded.and_then(|tex| tex.specular.as_ref()) {
            Some(tex) => (tex.width, tex.height, &tex.rgba),
            None => (1, 1, &BLACK),
        };
    let (texture, diffuse_view) = create_rgba_texture(
        device,
        queue,
        "studio preview texture",
        diff_w,
        diff_h,
        diff_pixels,
        diff_srgb,
    );
    let (_normal_texture, normal_view) = create_rgba_texture(
        device,
        queue,
        "studio normal texture",
        norm_w,
        norm_h,
        norm_pixels,
        false,
    );
    let (_specular_texture, specular_view) = create_rgba_texture(
        device,
        queue,
        "studio specular texture",
        spec_w,
        spec_h,
        spec_pixels,
        false,
    );
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("studio mesh bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&diffuse_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&specular_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    (texture, diffuse_view, bind_group)
}

#[allow(clippy::too_many_arguments)]
fn create_gpu(
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
    initial_vertices: &[MeshVertex],
    initial_indices: &[u32],
    max_vertices: usize,
    max_indices: usize,
    font: &FontAtlas,
    textures: &[LoadedTexture],
) -> Gpu {
    let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("studio uniforms"),
        size: std::mem::size_of::<Uniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("studio layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let preview_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("studio preview sampler"),
        // FO4 outfit UVs can cross the 0..1 tile edge (e.g. Vault 111 Suit's
        // right-side limbs use u > 1); wrap like the game instead of clamping
        // those vertices onto the atlas border.
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let (fallback_texture, fallback_view, bind_group) = create_texture_bind_group(
        &device,
        &queue,
        &bind_group_layout,
        &uniform_buffer,
        &preview_sampler,
        None,
    );
    let mut texture_objects = vec![fallback_texture];
    let mut texture_views = vec![fallback_view];
    let mut texture_bind_groups = Vec::with_capacity(textures.len());
    for loaded in textures {
        let (texture, view, group) = create_texture_bind_group(
            &device,
            &queue,
            &bind_group_layout,
            &uniform_buffer,
            &preview_sampler,
            Some(loaded),
        );
        texture_objects.push(texture);
        texture_views.push(view);
        texture_bind_groups.push(group);
    }
    let mesh_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("studio mesh shader"),
        source: wgpu::ShaderSource::Wgsl(MESH_SHADER.into()),
    });
    let mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("studio mesh layout"),
        bind_group_layouts: &[&bind_group_layout],
        push_constant_ranges: &[],
    });
    let mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("studio mesh pipeline"),
        layout: Some(&mesh_layout),
        vertex: wgpu::VertexState {
            module: &mesh_shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<MeshVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32, 3 => Float32x2, 4 => Float32],
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: &mesh_shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview: None,
        cache: None,
    });
    let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("studio vertices"),
        size: (max_vertices.max(1) * std::mem::size_of::<MeshVertex>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(initial_vertices));
    let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("studio indices"),
        size: (max_indices.max(1) * std::mem::size_of::<u32>()) as u64,
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&index_buffer, 0, bytemuck::cast_slice(initial_indices));

    let ui_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("studio ui shader"),
        source: wgpu::ShaderSource::Wgsl(UI_SHADER.into()),
    });
    let ui_bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("studio ui bind layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let ui_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("studio ui layout"),
        bind_group_layouts: &[&ui_bind_layout],
        push_constant_ranges: &[],
    });
    let ui_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("studio ui pipeline"),
        layout: Some(&ui_layout),
        vertex: wgpu::VertexState {
            module: &ui_shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<UiVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x3, 2 => Float32x2, 3 => Float32],
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: &ui_shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: false,
            depth_compare: wgpu::CompareFunction::Always,
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview: None,
        cache: None,
    });
    let ui_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("studio ui vertices"),
        size: 8 * 1024 * 1024,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let font_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("studio font atlas"),
        size: wgpu::Extent3d {
            width: font.width,
            height: font.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &font_texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &font.pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(font.width),
            rows_per_image: Some(font.height),
        },
        wgpu::Extent3d {
            width: font.width,
            height: font.height,
            depth_or_array_layers: 1,
        },
    );
    let font_view = font_texture.create_view(&Default::default());
    let font_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("studio font sampler"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let (logo_width, logo_height, logo_rgba) = load_logo_rgba();
    let logo_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("studio logo texture"),
        size: wgpu::Extent3d {
            width: logo_width,
            height: logo_height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &logo_texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &logo_rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(logo_width * 4),
            rows_per_image: Some(logo_height),
        },
        wgpu::Extent3d {
            width: logo_width,
            height: logo_height,
            depth_or_array_layers: 1,
        },
    );
    let logo_view = logo_texture.create_view(&Default::default());
    let logo_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("studio logo sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let ui_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("studio ui bind group"),
        layout: &ui_bind_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&font_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&font_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&logo_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(&logo_sampler),
            },
        ],
    });

    Gpu {
        device,
        queue,
        mesh: GpuMesh {
            pipeline: mesh_pipeline,
            bind_group,
            bind_group_layout,
            preview_sampler,
            uniform_buffer,
            vertex_buffer,
            index_buffer,
            index_count: initial_indices.len() as u32,
            texture_bind_groups,
            _texture_objects: texture_objects,
            _texture_views: texture_views,
        },
        ui: GpuUi {
            pipeline: ui_pipeline,
            buffer: ui_buffer,
            bind_group: ui_bind_group,
        },
    }
}

fn point_in_polygon(x: f32, y: f32, polygon: &[(f32, f32)]) -> bool {
    if polygon.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut previous = polygon.len() - 1;
    for index in 0..polygon.len() {
        let (xi, yi) = polygon[index];
        let (xj, yj) = polygon[previous];
        let intersects = ((yi > y) != (yj > y))
            && (x < (xj - xi) * (y - yi) / (yj - yi) + xi);
        if intersects {
            inside = !inside;
        }
        previous = index;
    }
    inside
}

fn convert_target_set_rank(name: &str) -> u8 {
    let lower = name.to_ascii_lowercase();
    if lower.contains("fusion girl") || lower.contains("atomic") {
        9
    } else if lower.contains("3bbb") {
        0
    } else if lower.contains("physics") {
        1
    } else if lower.contains("body") {
        3
    } else {
        5
    }
}

fn cycle_dialog_profile(current: &str, profile_names: &[String], direction: i32) -> String {
    let mut options: Vec<String> = Vec::with_capacity(profile_names.len() + 1);
    options.push(String::new());
    options.extend(profile_names.iter().cloned());
    let index = options
        .iter()
        .position(|option| option.eq_ignore_ascii_case(current.trim()))
        .unwrap_or(0);
    let length = options.len() as i32;
    let next = ((index as i32 + direction).rem_euclid(length)) as usize;
    options[next].clone()
}

fn parse_window_size(raw: &str) -> Option<(f64, f64)> {
    let lowered = raw.trim().to_ascii_lowercase();
    let (width, height) = lowered.split_once('x')?;
    let width: f64 = width.trim().parse().ok()?;
    let height: f64 = height.trim().parse().ok()?;
    if width >= 320.0 && height >= 240.0 {
        Some((width, height))
    } else {
        None
    }
}

fn expand_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    if trimmed == "~"
        && let Ok(home) = std::env::var("HOME")
    {
        return PathBuf::from(home);
    }
    PathBuf::from(trimmed)
}

fn copy_dir_recursive(source: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let target = dest.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

struct WindowState {
    surface: wgpu::Surface<'static>,
    window: Arc<Window>,
    config: wgpu::SurfaceConfiguration,
    depth: wgpu::TextureView,
    gpu: Gpu,
    width: f32,
    height: f32,
    rendered_frames: u32,
    draw_ranges: Vec<MeshDrawRange>,
    preview_vertex_buffer: wgpu::Buffer,
    preview_index_buffer: wgpu::Buffer,
    preview_vertex_capacity: usize,
    preview_index_capacity: usize,
    preview_uploaded_revision: u64,
    preview_texture_bind_groups: Vec<wgpu::BindGroup>,
    _preview_texture_objects: Vec<wgpu::Texture>,
    _preview_texture_views: Vec<wgpu::TextureView>,
}

struct Mannequin {
    session: MorphSession,
    visible: bool,
    preset_name: Option<String>,
    preset_big: Vec<f32>,
    preset_small: Vec<f32>,
}

struct App {
    args: Args,
    session: MorphSession,
    presets: Vec<slider::Preset>,
    startup_presets: Vec<slider::Preset>,
    preset_index: Option<usize>,
    selected: usize,
    scroll: usize,
    yaw: f32,
    pitch: f32,
    pan_x: f32,
    pan_y: f32,
    zoom: f32,
    cursor: PhysicalPosition<f64>,
    dragging_slider: bool,
    dragging_paint: bool,
    dragging_mesh: bool,
    dragging_pan: bool,
    state: Option<WindowState>,
    mode: Mode,
    editor: Option<WeightEditor>,
    paint_bone: usize,
    brush_radius: f32,
    brush_strength: f32,
    paint_mode: String,
    weights_out: PathBuf,
    status: String,
    font: FontAtlas,
    small_mode: bool,
    history: Vec<(Vec<f32>, Vec<f32>)>,
    redo: Vec<(Vec<f32>, Vec<f32>)>,
    textures: Vec<LoadedTexture>,
    shape_textures: HashMap<String, usize>,
    mannequin: Option<Mannequin>,
    mannequin_textures: HashMap<String, usize>,
    edit_shape: String,
    edit_tool: EditTool,
    edit_selection: BTreeSet<u16>,
    edit_undo: Vec<EditAction>,
    edit_redo: Vec<EditAction>,
    dragging_select: bool,
    dragging_lasso: bool,
    lasso_points: Vec<(f32, f32)>,
    dragging_brush_select: bool,
    brush_select_subtract: bool,
    selection_additive: bool,
    selection_subtractive: bool,
    dragging_edit: bool,
    selection_box: Option<((f32, f32), (f32, f32))>,
    edit_drag_offsets: BTreeMap<u16, glam::Vec3>,
    edit_dirty: bool,
    project_dir: PathBuf,
    menu_open: bool,
    prompt: Option<Prompt>,
    modifiers: winit::keyboard::ModifiersState,
    quit_requested: bool,
    settings: Settings,
    settings_path: PathBuf,
    settings_open: bool,
    settings_selected: usize,
    capturing_binding: Option<usize>,
    hidden_shapes: BTreeSet<String>,
    show_textures: bool,
    alpha_cutout: bool,
    layers_open: bool,
    right_pressed: bool,
    right_press_origin: (f64, f64),
    right_dragged: bool,
    confirm_quit_open: bool,
    controls_open: bool,
    controls_scroll: usize,
    build_dialog: Option<BuildDialog>,
    batch_dialog: Option<BatchDialog>,
    batch_progress: std::sync::Arc<Mutex<BatchUiProgress>>,
    batch_result: std::sync::Arc<Mutex<Option<Result<BatchUiOutcome, String>>>>,
    convert_dialog: Option<ConvertDialog>,
    material_dialog: Option<MaterialSwapDialog>,
    material_preview_revision: u64,
    layout_dialog: Option<ArchiveLayoutDialog>,
    workspace: Workspace,
    profiles: Vec<Profile>,
    mods: Vec<ModRecord>,
    custom_categories: Vec<String>,
    selected_profile: usize,
    selected_mod: Option<String>,
    new_category_for_mod: Option<String>,
    rename_mod_for: Option<String>,
    mod_scroll: usize,
    mods_status: String,
    mod_search: String,
    mod_search_active: bool,
    mods_tooltip_until: Option<Instant>,
    mods_tooltip_hovering: bool,
    mods_loaded: bool,
    mod_order_edges: Vec<(String, String)>,
    mods_confirm: Option<ModsConfirm>,
    mods_sidebar_pinned: bool,
    mods_sidebar_peek: bool,
    studio_sidebar_pinned: bool,
    studio_sidebar_peek: bool,
    nexus_key_set: bool,
    nexus_usage: Option<NexusUsage>,
    game_paths: modsmith_core::config::GamePaths,
    nexus_user: Option<String>,
    mod_context: Option<ModContextMenu>,
    mod_drag: Option<ModDragState>,
    profile_context: Option<ProfileContextMenu>,
    play_in_progress: Option<String>,
    play_result: std::sync::Arc<Mutex<Option<Result<String, String>>>>,
    collections_open: bool,
    collections_slug: String,
    collections_input_focus: bool,
    collections_optional: bool,
    collections_state: Option<collections::CollectionState>,
    collections_downloads: Vec<download::DownloadEntry>,
    collections_selected_download: Option<usize>,
    collections_scroll: usize,
    collections_busy: bool,
    collections_message: String,
    collections_delete_confirm: Option<String>,
    collections_result: std::sync::Arc<Mutex<Option<Result<String, String>>>>,
    collection_tools_dialog: Option<CollectionToolsDialog>,
    collection_tool_hidden: bool,
    collection_tool_result: std::sync::Arc<Mutex<Option<Result<String, String>>>>,
    games_dialog: Option<GamesDialog>,
    fomod_dialog: Option<FomodDialog>,
    import_dialog: Option<ImportDialog>,
    preset_dialog: Option<PresetDialog>,
    set_dialog: Option<SetDialog>,
    nexus_dialog: Option<NexusDownloadDialog>,
    nexus_busy: bool,
    nexus_result: std::sync::Arc<Mutex<Option<Result<NexusUiResult, String>>>>,
    mod_update_busy: bool,
    mod_update_result: std::sync::Arc<Mutex<Option<Result<String, String>>>>,
    records_index: Option<records::RecordsIndex>,
    records_busy: bool,
    records_result: std::sync::Arc<Mutex<Option<Result<records::RecordsIndex, String>>>>,
    records_progress: std::sync::Arc<Mutex<String>>,
    records_error: Option<String>,
    records_status: String,
    records_search: String,
    records_search_active: bool,
    records_filtered: Vec<usize>,
    records_selected: usize,
    records_provider_selected: usize,
    records_scroll: usize,
    records_plugin_scroll: usize,
    records_plugin_filter: Option<usize>,
    records_detail: Option<(String, records::RecordDetail)>,
    records_detail_scroll: usize,
    records_browse: Option<PluginBrowseState>,
    records_browse_filtered: Vec<usize>,
    records_base: Option<RecordsBaseTarget>,
    records_batch_confirm: Option<(usize, usize)>,
    override_dialog: Option<OverrideDialog>,
}

impl App {
    fn update_mod_drag_autoscroll(&mut self, now: Instant) -> bool {
        let Some((state_width, state_height)) =
            self.state.as_ref().map(|state| (state.width, state.height))
        else {
            return false;
        };
        let Some(drag) = self.mod_drag.as_ref() else {
            return false;
        };
        if !drag.dragging || drag.max_scroll == 0 {
            return false;
        }
        let direction = mod_drag_scroll_direction(
            drag.pointer_y,
            self.mods_list_top(state_width),
            state_height,
        );
        if direction == 0 {
            if let Some(drag) = self.mod_drag.as_mut() {
                drag.last_scroll_at = None;
            }
            return false;
        }
        let due = self
            .mod_drag
            .as_ref()
            .and_then(|drag| drag.last_scroll_at)
            .is_none_or(|last| {
                now.duration_since(last)
                    >= Duration::from_millis(MOD_DRAG_SCROLL_INTERVAL_MS)
            });
        if !due {
            return true;
        }
        let max_scroll = self
            .mod_drag
            .as_ref()
            .map(|drag| drag.max_scroll)
            .unwrap_or(0);
        let new_scroll = if direction < 0 {
            self.mod_scroll.saturating_sub(1)
        } else {
            (self.mod_scroll + 1).min(max_scroll)
        };
        if new_scroll == self.mod_scroll {
            return false;
        }
        self.mod_scroll = new_scroll;
        if let Some(drag) = self.mod_drag.as_mut() {
            drag.last_scroll_at = Some(now);
        }
        true
    }

    fn mannequin_meshes(&self, visible_only: bool) -> Vec<Mesh> {
        let Some(mannequin) = &self.mannequin else {
            return Vec::new();
        };
        if visible_only && !mannequin.visible {
            return Vec::new();
        }
        if self.small_mode && mannequin.session.set().gen_weights {
            mannequin.session.morphed_meshes_small()
        } else {
            mannequin.session.morphed_meshes()
        }
    }

    /// Copy the current outfit slider values to matching mannequin sliders.
    /// The mannequin keeps its own preset values for body-only sliders.
    fn sync_mannequin(&mut self) {
        let Some(mannequin) = &mut self.mannequin else {
            return;
        };
        let outfit_sliders: Vec<(String, f32, f32)> = self
            .session
            .set()
            .sliders
            .iter()
            .enumerate()
            .map(|(index, slider)| {
                (
                    slider.name.clone(),
                    self.session.value(index),
                    self.session.small_value(index),
                )
            })
            .collect();
        let mannequin_names: Vec<String> = mannequin
            .session
            .set()
            .sliders
            .iter()
            .map(|slider| slider.name.clone())
            .collect();
        for (name, big, small) in outfit_sliders {
            if !mannequin_names
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(&name))
            {
                continue;
            }
            mannequin.session.set_value_by_name(&name, big);
            if mannequin.session.set().gen_weights {
                mannequin.session.set_small_value_by_name(&name, small);
            }
        }
    }

    fn current_meshes(&self) -> Vec<Mesh> {
        if self.small_mode {
            self.session.morphed_meshes_small()
        } else {
            self.session.morphed_meshes()
        }
    }

    fn current_value(&self, index: usize) -> f32 {
        if self.small_mode {
            self.session.small_value(index)
        } else {
            self.session.value(index)
        }
    }

    fn set_current_value(&mut self, index: usize, value: f32) {
        if self.small_mode {
            self.session.set_small_value(index, value);
        } else {
            self.session.set_value(index, value);
        }
    }

    fn push_history(&mut self) {
        let snapshot = self.session.values_snapshot();
        if self.history.last() != Some(&snapshot) {
            self.history.push(snapshot);
            if self.history.len() > 100 {
                self.history.remove(0);
            }
            self.redo.clear();
        }
    }

    fn mesh_data(&self) -> (Vec<MeshVertex>, Vec<u32>, Vec<MeshDrawRange>) {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut ranges = Vec::new();

        let outfit_meshes = self.current_meshes();
        for mesh in &outfit_meshes {
            if self
                .hidden_shapes
                .contains(&mesh.name.to_ascii_lowercase())
            {
                continue;
            }
            let base = vertices.len() as u32;
            let paint_this = self.mode == Mode::Weights
                && self
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.shape_name().eq_ignore_ascii_case(&mesh.name))
                && mesh.positions.len()
                    == self.editor.as_ref().map(|e| e.vertex_count()).unwrap_or(0);
            let texture = self
                .shape_textures
                .get(&mesh.name.to_ascii_lowercase())
                .copied();
            let has_uv = mesh.uvs.len() == mesh.positions.len();
            let use_texture = self.show_textures && texture.is_some() && has_uv;
            let alpha_cutout = use_texture
                && self.alpha_cutout
                && texture
                    .and_then(|index| self.textures.get(index))
                    .is_some_and(|loaded| loaded.has_alpha);
            let first_index = indices.len() as u32;
            for (index, (p, n)) in mesh.positions.iter().zip(&mesh.normals).enumerate() {
                // Selection is drawn as a cyan outline overlay (no face tint), so
                // the textured surface and clipping stay fully visible while editing.
                let weight = if paint_this {
                    self.editor
                        .as_ref()
                        .map(|e| e.bone_weight(self.paint_bone as u8, index))
                        .unwrap_or(0.0)
                } else {
                    0.0
                };
                let uv = if has_uv { mesh.uvs[index] } else { [0.0, 0.0] };
                vertices.push(MeshVertex {
                    position: *p,
                    normal: *n,
                    weight,
                    uv,
                    textured: if use_texture {
                        if alpha_cutout { 2.0 } else { 1.0 }
                    } else {
                        0.0
                    },
                });
            }
            indices.extend(mesh.indices.iter().map(|index| index + base));
            if !mesh.indices.is_empty() {
                ranges.push(MeshDrawRange {
                    first_index,
                    index_count: mesh.indices.len() as u32,
                    texture: if use_texture { texture } else { None },
                });
            }
        }

        // Reference mannequin: preview-only geometry, never part of the weight
        // editor or any export.
        let mannequin_meshes = self.mannequin_meshes(true);
        for mesh in &mannequin_meshes {
            let base = vertices.len() as u32;
            let texture = self
                .mannequin_textures
                .get(&mesh.name.to_ascii_lowercase())
                .copied();
            let has_uv = mesh.uvs.len() == mesh.positions.len();
            let use_texture = self.show_textures && texture.is_some() && has_uv;
            let alpha_cutout = use_texture
                && self.alpha_cutout
                && texture
                    .and_then(|index| self.textures.get(index))
                    .is_some_and(|loaded| loaded.has_alpha);
            let first_index = indices.len() as u32;
            for (index, (p, n)) in mesh.positions.iter().zip(&mesh.normals).enumerate() {
                let uv = if has_uv { mesh.uvs[index] } else { [0.0, 0.0] };
                vertices.push(MeshVertex {
                    position: *p,
                    normal: *n,
                    weight: 0.0,
                    uv,
                    textured: if use_texture {
                        if alpha_cutout { 2.0 } else { 1.0 }
                    } else {
                        0.0
                    },
                });
            }
            indices.extend(mesh.indices.iter().map(|index| index + base));
            if !mesh.indices.is_empty() {
                ranges.push(MeshDrawRange {
                    first_index,
                    index_count: mesh.indices.len() as u32,
                    texture: if use_texture { texture } else { None },
                });
            }
        }
        (vertices, indices, ranges)
    }

    fn refresh_meshes(&self, state: &mut WindowState) {
        let (vertices, indices, ranges) = self.mesh_data();
        state
            .gpu
            .queue
            .write_buffer(&state.gpu.mesh.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        state
            .gpu
            .queue
            .write_buffer(&state.gpu.mesh.index_buffer, 0, bytemuck::cast_slice(&indices));
        state.gpu.mesh.index_count = indices.len() as u32;
        state.draw_ranges = ranges;
    }

    fn scene_geometry(&self) -> (Vec3, f32) {
        let mut meshes = self.current_meshes();
        // Include the body reference in the framing even when hidden, so
        // toggling the mannequin does not change the zoom/center.
        meshes.extend(self.mannequin_meshes(false));
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for mesh in &meshes {
            for p in &mesh.positions {
                let v = Vec3::from(*p);
                min = min.min(v);
                max = max.max(v);
            }
        }
        let center = (min + max) * 0.5;
        let radius = ((max - min).length() * 0.5).max(1e-3);
        (center, radius)
    }

    fn rotation_matrix(&self) -> Mat4 {
        Mat4::from_rotation_y(self.yaw)
            * Mat4::from_rotation_x(self.pitch)
            * Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2)
    }

    fn compute_model(&self) -> Mat4 {
        let (center, radius) = self.scene_geometry();
        // Convert NIF Z-up to view Y-up first, then apply user orbit rotations
        // around the world axes (yaw = vertical turntable, pitch = tilt).
        Mat4::from_scale(Vec3::splat(1.0 / radius))
            * self.rotation_matrix()
            * Mat4::from_translation(-center)
    }

    fn compute_mvp(&self, state: &WindowState) -> Mat4 {
        let model = self.compute_model();
        // NDC spans the full window width; the sidebar is an opaque UI overlay
        // and the projection is shifted right by half the sidebar below. Using
        // the remaining viewport width as aspect here would divide by the
        // aspect twice and stretch the model horizontally whenever the sidebar
        // is expanded.
        let camera_aspect = state.width.max(1.0) / state.height.max(1.0);
        let eye = Vec3::new(0.0, 0.0, 2.6 / self.zoom);
        let look = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let view = Mat4::from_translation(Vec3::new(-self.pan_x, -self.pan_y, 0.0)) * look;
        let projection = Mat4::perspective_rh(45f32.to_radians(), camera_aspect, 0.05, 40.0);
        let panel_shift_ndc = (self.studio_sidebar_width() / state.width).clamp(0.0, 1.0);
        let offset = Mat4::from_translation(Vec3::new(panel_shift_ndc, 0.0, 0.0));
        offset * projection * view * model
    }

    fn paint_at_cursor(&mut self, state: &mut WindowState) {
        if self.mode != Mode::Weights {
            return;
        }
        let Some(editor) = self.editor.as_ref() else {
            self.status = "no weight editor for this shape".to_owned();
            return;
        };
        if self.paint_bone >= editor.bones().len() {
            return;
        }
        let mvp = self.compute_mvp(state);
        let cursor_x = self.cursor.x as f32;
        let cursor_y = self.cursor.y as f32;
        let radius_sq = self.brush_radius * self.brush_radius;
        let mut indices: Vec<u16> = Vec::new();
        for (index, position) in editor.positions().iter().enumerate() {
            let clip = mvp * Vec4::new(position[0], position[1], position[2], 1.0);
            if clip.w <= 1e-5 {
                continue;
            }
            let ndc = clip.truncate() / clip.w;
            let sx = (ndc.x * 0.5 + 0.5) * state.width;
            let sy = (1.0 - (ndc.y * 0.5 + 0.5)) * state.height;
            if sx < self.studio_sidebar_width() {
                continue;
            }
            let dx = sx - cursor_x;
            let dy = sy - cursor_y;
            if dx * dx + dy * dy <= radius_sq {
                indices.push(index as u16);
            }
        }
        if indices.is_empty() {
            return;
        }
        let changed = {
            let editor = self.editor.as_mut().unwrap();
            editor.paint_indices(
                self.paint_bone as u8,
                &indices,
                self.brush_strength * 0.15,
                self.paint_mode.as_str(),
            )
        };
        if changed > 0 {
            self.refresh_meshes(state);
            self.status = format!("painted {} vertices", changed);
        }
    }

    fn layer_count(&self) -> usize {
        self.session.set().shapes.len() + usize::from(self.mannequin.is_some()) + 2
    }

    fn layers_origin(&self, width: f32) -> (f32, f32) {
        (width - LAYERS_WIDTH - 10.0, MENU_HEIGHT + 10.0)
    }

    fn toggle_mannequin_layer(&mut self) {
        if let Some(mannequin) = &mut self.mannequin {
            mannequin.visible = !mannequin.visible;
            self.status = if mannequin.visible {
                "mannequin body ON (preview only, never exported)".to_owned()
            } else {
                "mannequin body OFF".to_owned()
            };
        } else {
            self.status = "no mannequin layer in this project".to_owned();
        }
    }

    fn layer_click(&mut self, x: f32, y: f32, width: f32) -> bool {
        let (origin_x, origin_y) = self.layers_origin(width);
        let height = LAYERS_HEADER_HEIGHT + self.layer_count() as f32 * LAYER_ROW_HEIGHT + 6.0;
        if x < origin_x || x > origin_x + LAYERS_WIDTH || y < origin_y || y > origin_y + height {
            return false;
        }
        let relative = y - origin_y - LAYERS_HEADER_HEIGHT;
        if relative < 0.0 {
            return true;
        }
        let row = (relative / LAYER_ROW_HEIGHT).floor() as usize;
        let shape_count = self.session.set().shapes.len();
        if row < shape_count {
            let name = self.session.set().shapes[row].name.clone();
            let key = name.to_ascii_lowercase();
            if self.hidden_shapes.contains(&key) {
                self.hidden_shapes.remove(&key);
                self.status = format!("layer visible: {name}");
            } else {
                self.hidden_shapes.insert(key);
                self.status = format!("layer hidden: {name}");
            }
        } else if row == shape_count && self.mannequin.is_some() {
            self.toggle_mannequin_layer();
        } else if row == shape_count + usize::from(self.mannequin.is_some()) {
            self.show_textures = !self.show_textures;
            self.status = if self.show_textures {
                "textures ON".to_owned()
            } else {
                "textures OFF (flat shading)".to_owned()
            };
        } else if row == shape_count + usize::from(self.mannequin.is_some()) + 1 {
            self.alpha_cutout = !self.alpha_cutout;
            self.status = if self.alpha_cutout {
                "alpha cutout ON (transparent texture pixels < 0.5 are discarded)".to_owned()
            } else {
                "alpha cutout OFF (textures rendered opaque)".to_owned()
            };
        } else {
            return false;
        }
        true
    }

    fn controls_lines(&self) -> Vec<String> {
        let st = &self.settings;
        vec![
            "GENERAL".to_owned(),
            format!("  File menu: click 'File'. Save preset [{}]  Load preset... [L] / Ctrl+L  Next preset [{}]  Reset sliders [{}]", st.save_preset, st.next_preset, st.reset_sliders),
            format!("  Undo [{}]  Redo [{}]  Toggle mannequin body [{}]  Front view/camera reset [{}]", st.undo, st.redo, st.toggle_body, st.camera_reset),
            format!("  Toggle big/small weights [{}];  Tab cycles modes: Sliders -> Edit -> Weights", st.toggle_variant),
            "  File > New = empty mannequin (Ctrl+N); Import Clothing... from installed mods or a .nif path (Ctrl+I)".to_owned(),
            "  Empty mannequin starts with the game/body preview preset (auto; override with --mannequin-preset NAME or none)".to_owned(),
            "  Extra preset XML files: --preset-file <file.xml> (repeatable) e.g. Ess.xml from a mod/game folder".to_owned(),
            "  File > Load Preset... (Ctrl+L or [L], or click the PRESET bar in the slider sidebar): pick/filter a preset; on an empty/static mannequin it sets the game/body".to_owned(),
            "    preset, on an outfit project it sets the outfit sliders (Up/Down, Enter Load, Esc cancel);".to_owned(),
            "    Browse... opens a path prompt to import a preset .xml into <project>/SliderPresets (no overwrite).".to_owned(),
            "  Ctrl+O Open project, Ctrl+S Save, Ctrl+Shift+S Save as, Ctrl+B Build Mod, Ctrl+Shift+B Batch Build, Ctrl+M Material Swap, Ctrl+E Export NIF".to_owned(),
            "  Ctrl+Shift+C Convert to Body: 84 CBBE sliders -> CBBE Body Physics/3BBB (exact + normalized + --map aliases),".to_owned(),
            "    warnings for skipped/unmapped sliders, or Conform current outfit to target body; Fusion Girl/Atomic Girl not supported.".to_owned(),
            "  Materials tab: pick a slot (1), filter/pick a .bgsm/.bgem material (2); click = assign + live 3D preview,".to_owned(),
            "    toggle Workbench skin for a dynamic MSWP/OMOD plugin + craftable item (Armor Workbench slot) instead of static NIF rewrite;".to_owned(),
            "    E in Workbench mode overrides an existing ARMO (<plugin>[:<0xFormID|editor-id>]); blank clears; first-person sibling NIF is auto-detected.".to_owned(),
            "    Enter on APPLY & INSTALL packages swapped NIF / MSWP plugin + material + textures as a new mod; Esc/CLEAR clears assignments.".to_owned(),
            "    Open it from Studio File > Material Swap... (Ctrl+M), or select a mod in Mods and click Materials...;".to_owned(),
            "    the swap runs in its own tab with its own preview and does not change the Studio preview.".to_owned(),
            "  Right-click in the 3D view (no drag): open/close LAYERS (shapes, mannequin, textures, alpha cutout)".to_owned(),
            "  Esc: close menu/popup, else quit (with confirmation when enabled in Settings)".to_owned(),
            "  Workspace tabs: click 'Mods' or 'Studio'. Mods: click profile, click mod name selects,".to_owned(),
            "    Ctrl+F searches mods (name/id/category); type filters live, Enter selects first match, Esc clears;".to_owned(),
            "    click the [x] checkbox to enable/disable; drag an enabled mod row up/down within its category to".to_owned(),
            "    reorder load order (green drop line, Esc cancels); drag near the top/bottom of the window auto-scrolls the list;".to_owned(),
            "    right-click a mod > Rename mod... edits its display title; right-click > Set category... > + New category... adds".to_owned(),
            "    a custom category; hovering the mod list briefly shows the controls tooltip (2 seconds).".to_owned(),
            "    buttons Refresh / Deploy / Purge (confirm) / Sync Plugins / Add Mod / New Profile / View / Collections / Nexus / Materials / Export / Import; (Export = ModSmith archive for Steam Deck; Import also accepts mo2:<instance>::<profile> and vortex:<state.json>::<profile>)".to_owned(),
            "    Add Mod on an ambiguous archive opens Select Data folder (multiple candidate roots; Up/Down, Enter installs, Esc cancels);".to_owned(),
            "    CLI: mods roots <archive> lists candidates, mods add <archive> --data-root \"<path>\" picks one.".to_owned(),
            "    View: Load Order/Category toggles category grouping vs flat load-order view; #n = load order; F5 refresh, Tab -> Studio.".to_owned(),
            "    Collections dialog: type slug or Nexus URL, Enter installs, Tab optional, Tools... lists/runs collection tools;".to_owned(),
            "      Check (dry-run) inspects collection without downloading; click a download to select,".to_owned(),
            "      Import selected / Delete selected (confirm), Refresh, Tools... (collection tools), wheel scrolls, Esc closes.".to_owned(),
            "    Nexus...: paste nxm:// link or Nexus mod URL; Enter/Fetch lists files, Download installs/enables in profile;".to_owned(),
            "    right-click a mod > Configure FOMOD...: Up/Down option, Space/click toggles, Enter applies, Esc cancels;".to_owned(),
            "    Settings row 'Plugins: sort with LOOT masterlist' toggles LOOT sorting during Sync Plugins (on by default).".to_owned(),
            "  Records tab (Fallout 4): read-only plugin load order + record conflict browser; F5 refreshes, wheel/click scrolls,".to_owned(),
            "    click a plugin to filter, B browses all records of that mod plugin (not only conflicts), Ctrl+F or / searches;".to_owned(),
            "    Up/Down/PageUp/PageDown selects; click a provider row or [ / ] selects the editable source provider;".to_owned(),
            "    [ITM]/[UDR] mark cleanup candidates; detail pane shows provider chain (last = winner).".to_owned(),
            "    O opens xEdit-style side-by-side columns: REF column 1 is the master, or the selected mod when the master is".to_owned(),
            "    base game (R cycles the reference mod); EDIT* is the source column whose cells Enter/Space edits; differences are amber;".to_owned(),
            "    Enter on a missing source field copies it from REF/another provider; C copies the REF value over an existing field;".to_owned(),
            "    A adds a new subrecord (SIG:HEXBYTES, SIG:hex:BYTES or SIG:text:TEXT); Delete removes a source field; Ctrl+Z/Y undo/redo;".to_owned(),
            "    Ctrl+S saves the override from EDIT* into a new .esp/.esl mod in PATCHES or appends to the active Ctrl+N base".to_owned(),
            "    (base target persists across restarts; T toggles base/new mod; source plugins are never modified).".to_owned(),
            "    P twice batch-appends the selected provider's plugin records for all filtered conflicts into the active base;".to_owned(),
            "    C writes a cleaned copy of a mod plugin: ITM records removed, empty groups pruned, UDR refs undeleted+disabled".to_owned(),
            "    (source untouched; cleaned copy becomes a PATCHES mod with the same filename; C also works in B browse mode).".to_owned(),
            "    right-click > Check Nexus update compares the installed Nexus file with the latest primary file (API key needed);".to_owned(),
            "    right-click > Open Nexus page opens the mod page in the browser for instructions (no API key needed).".to_owned(),
            "  Mods workspace only — list font: Ctrl + / Ctrl - (1px steps), Ctrl+0 resets to 14px".to_owned(),
            "  Sidebar pin: click 'P' in the top-right corner of the sidebar to pin/unpin it;".to_owned(),
            "    unpinned collapses to a thin left bar — hover the left edge to peek (default pinned).".to_owned(),
            String::new(),
            "SLIDERS MODE".to_owned(),
            "  Workflow: Load Body / Set... (top bar) -> adjust body sliders -> BATCH BUILD... (bottom-right) -> S saves preset -> Esc quits".to_owned(),
            "  LOAD BODY / SET... lists body sets first (CBBE Body, CBBE Body Physics, ...), then outfits; type to filter, Enter loads".to_owned(),
            "  Up/Down select slider, Left/Right adjust value, click/drag the track".to_owned(),
            "  Wheel in 3D view: zoom; wheel over left panel: scroll slider list".to_owned(),
            "  BATCH BUILD... (bottom-right) or Ctrl+Shift+B builds all/filtered sets with the current Studio slider values;".to_owned(),
            "    blank preset field = current sliders, type \"-\" for raw defaults, or type a loaded preset name".to_owned(),
            String::new(),
            "EDIT MODE".to_owned(),
            format!("  [{}] Select (drag a box; cyan outline)   [{}] Move (drag selection)", st.tool_select, st.tool_move),
            format!("  [{}] Inflate (drag up/right)   [{}] Deflate (drag up/right)   [{}] Smooth (click selection)", st.tool_inflate, st.tool_deflate, st.tool_smooth),
            format!("  Wheel: nudge selection ({} px/notch); Alt+wheel: zoom view", st.nudge_pixels_per_wheel_notch),
            format!("  Nudge one pixel: [{}] inflate / [{}] deflate   Select all [{}]   Clear selection [{}]", st.nudge_plus, st.nudge_minus, st.select_all, st.clear_selection),
            "  Delete/Backspace or DEL button: delete selected vertices (not undoable; save project to persist)".to_owned(),
            "  CONF button or File > Conform to Mannequin Body: add missing body slider data from mannequin".to_owned(),
            "  [6] Lasso select (drag loop)   [7] Brush select (drag; Shift/Ctrl subtract; [ ] radius)".to_owned(),
            "  [8] Flatten selection toward average plane   [9] Pinch selection toward center (click to apply)".to_owned(),
            "  Select modifiers: Shift adds to selection, Ctrl subtracts (box/lasso/brush).".to_owned(),
            "  Left sidebar: click a shape or Up/Down selects active shape; toolbar buttons mirror 1-9 + DEL/CNF".to_owned(),
            "  Right drag: rotate camera; middle drag: pan; wheel: nudge; Alt+wheel: zoom; F: front view".to_owned(),
            String::new(),
            "WEIGHTS MODE".to_owned(),
            "  Left drag: paint chosen bone; Right drag: rotate; middle drag: pan; wheel: zoom".to_owned(),
            "  Up/Down/PgUp/PgDn: choose bone; [ / ]: brush radius; Left/Right: strength; M: add/subtract/set".to_owned(),
            "  S: save painted weights NIF (see --weights-out)".to_owned(),
            String::new(),
            "FILE / TEXT INPUT".to_owned(),
            "  Type path/name, Backspace deletes, Enter accepts, Esc cancels".to_owned(),
            "  Settings (File > Settings...): rebind keys with Enter, adjust values with Left/Right;".to_owned(),
            "    Nexus API key row opens a masked input and validates/saves it; usage (hourly/daily) is in the bottom bar".to_owned(),
            "    Fallout 4 install path / Proton-Wine prefix / launch command rows: Enter opens a path/command prompt; empty clears to auto".to_owned(),
            "    Games row opens Manage games: toggle managed per game, set a manual install path to add, clear path".to_owned(),
            "  F1 toggles this Controls / Help popup; Up/Down/PgUp/PgDn/wheel scroll it".to_owned(),
        ]
    }

    fn request_quit(&mut self) {
        self.menu_open = false;
        if self.settings.confirm_on_quit {
            self.confirm_quit_open = true;
        } else {
            self.quit_requested = true;
        }
    }

    fn delete_selected_vertices(&mut self, state: &mut WindowState) {
        if self.edit_selection.is_empty() {
            self.status = "select vertices first to delete".to_owned();
            return;
        }
        let indices: Vec<u16> = self.edit_selection.iter().copied().collect();
        match self.session.delete_vertices(&self.edit_shape, &indices) {
            Ok(removed) => {
                self.edit_selection.clear();
                self.edit_undo.clear();
                self.edit_redo.clear();
                self.edit_drag_offsets.clear();
                self.edit_dirty = true;
                self.editor = None;
                self.status = format!(
                    "deleted {removed} vertices from {} (not undoable; save project to persist; weights reopen after reopen)",
                    self.edit_shape
                );
                self.apply_values_from_session(state);
            }
            Err(error) => self.status = format!("delete failed: {error}"),
        }
    }

    fn conform_to_mannequin(&mut self, state: &mut WindowState) {
        if self.session.set().shapes.is_empty() || !self.session.source_nif().is_file() {
            self.status = "nothing to conform yet: File > New + Import Clothing... first".to_owned();
            return;
        }
        let Some(mannequin) = &self.mannequin else {
            self.status = "no mannequin body loaded (start with --mannequin-set)".to_owned();
            return;
        };
        let body_dir = mannequin.session.base_dir().to_path_buf();
        let body_set = mannequin.session.set().clone();
        match self.apply_conform_to_body(state, &body_dir, &body_set) {
            Ok(message) => self.status = message,
            Err(error) => self.status = error,
        }
    }

    fn apply_conform_to_body(
        &mut self,
        state: &mut WindowState,
        body_dir: &Path,
        body_set: &slider::SliderSet,
    ) -> Result<String, String> {
        if self.session.set().shapes.is_empty() || !self.session.source_nif().is_file() {
            return Err(
                "nothing to conform yet: File > New + Import Clothing... first".to_owned(),
            );
        }
        let outfit_dir = self.project_dir.clone();
        let outfit_set = self.session.set().clone();
        let (new_set, report, osd) = modsmith_studio::morph::conform_set(
            &outfit_dir,
            &outfit_set,
            body_dir,
            body_set,
            10,
            0,
        )
        .map_err(|error| format!("conform failed: {error}"))?;
        if osd.data.is_empty() {
            return Ok("already conformed; no new slider data needed".to_owned());
        }
        let shape_dir = outfit_dir.join("ShapeData").join(if new_set.data_folder.is_empty() {
            "."
        } else {
            new_set.data_folder.as_str()
        });
        osd.write(&shape_dir.join(&report.osd_file))
            .map_err(|error| format!("conform OSD write failed: {error}"))?;
        let Some(osp_path) = slider::find_slider_set_file(&outfit_dir, &outfit_set.name) else {
            return Err("conform failed: source OSP not found".to_owned());
        };
        let text = modsmith_studio::read_text_lossy(&osp_path)
            .map_err(|error| format!("conform OSP read failed: {error}"))?;
        let mut all_sets = slider::parse_slider_sets(&text)
            .map_err(|error| format!("conform OSP parse failed: {error}"))?;
        for candidate in &mut all_sets {
            if candidate.name.eq_ignore_ascii_case(&outfit_set.name) {
                *candidate = new_set.clone();
            }
        }
        slider::write_slider_set_file(&osp_path, &all_sets)
            .map_err(|error| format!("conform OSP write failed: {error}"))?;
        let set_name = outfit_set.name.clone();
        self.open_project(state, outfit_dir, Some(&set_name));
        if self.status.starts_with("open failed") {
            return Err(self.status.clone());
        }
        Ok(format!(
            "conformed '{}' to '{}': {} slider data record(s) added ({})",
            report.set, report.body_set, report.osd_data_records, report.osd_file
        ))
    }

    fn do_build_mod(&self) -> Result<String, String> {
        let dialog = self
            .build_dialog
            .as_ref()
            .ok_or_else(|| "no build dialog open".to_owned())?;
        let mod_name = dialog.mod_name.trim().to_owned();
        if mod_name.is_empty() {
            return Err("mod name is empty".to_owned());
        }
        if self.session.set().shapes.is_empty() || !self.session.source_nif().is_file() {
            return Err("nothing to build yet: File > New + Import Clothing... first".to_owned());
        }
        let craft_name = dialog.craft_name.trim().to_owned();
        let set = self.session.set().clone();
        let normalized_output = set.output_path.replace('\\', "/");
        let output_path = normalized_output.trim_matches('/').to_owned();
        let path_under_meshes = output_path
            .get(..7)
            .is_some_and(|head| head.eq_ignore_ascii_case("meshes/"))
            || output_path.eq_ignore_ascii_case("meshes");
        if !craft_name.is_empty() && !path_under_meshes {
            return Err(format!(
                "craftable item requires OutputPath under Meshes/ (got '{}')",
                set.output_path
            ));
        }
        if let Some(parent) = Path::new(&output_path).components().find(|c| c.as_os_str() == "..") {
            let _ = parent;
            return Err(format!("invalid OutputPath '{}'", set.output_path));
        }
        let temp_dir = std::env::temp_dir().join(format!(
            "modsmith-gui-build-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let staged_root = temp_dir.join("staged");
        std::fs::create_dir_all(&staged_root).map_err(|e| e.to_string())?;
        let cleanup = |temp: &Path| {
            let _ = std::fs::remove_dir_all(temp);
        };
        let base_nif = temp_dir.join("base.nif");
        if let Err(error) = self.session.write_base_nif(&base_nif) {
            cleanup(&temp_dir);
            return Err(format!("staging edited base NIF failed: {error}"));
        }
        let variants: Vec<(bool, String)> = if set.gen_weights {
            vec![
                (false, modsmith_studio::morph::output_nif_name_variant(&set, false)),
                (true, modsmith_studio::morph::output_nif_name_variant(&set, true)),
            ]
        } else {
            vec![(false, modsmith_studio::morph::output_nif_name(&set))]
        };
        let output_dir = staged_root.join(&output_path);
        if let Err(error) = std::fs::create_dir_all(&output_dir) {
            cleanup(&temp_dir);
            return Err(error.to_string());
        }
        let tri_meta = if set.prevent_morph_file {
            None
        } else {
            Some(tri_data_relative_path(&set.output_path, &set.output_file))
        };
        let meshes_big = self.session.morphed_meshes();
        let meshes_small = if set.gen_weights {
            Some(self.session.morphed_meshes_small())
        } else {
            None
        };
        let empty_zaps = BTreeMap::new();
        let zaps_big = if self.mode == Mode::Edit {
            empty_zaps.clone()
        } else {
            self.session.zapped_indices(false)
        };
        let zaps_small = if set.gen_weights {
            if self.mode == Mode::Edit {
                empty_zaps.clone()
            } else {
                self.session.zapped_indices(true)
            }
        } else {
            empty_zaps.clone()
        };
        for (small, filename) in &variants {
            let dest = output_dir.join(filename);
            let meshes = if *small {
                meshes_small.as_ref().expect("small meshes")
            } else {
                &meshes_big
            };
            let zaps = if *small { &zaps_small } else { &zaps_big };
            if let Err(error) = modsmith_studio::morph::write_morphed_nif_from_source(
                &base_nif,
                meshes,
                &dest,
                tri_meta.as_deref(),
                zaps,
            ) {
                cleanup(&temp_dir);
                return Err(format!("write built NIF failed: {error}"));
            }
        }
        if !set.prevent_morph_file {
            let tri_name = format!(
                "{}.tri",
                set.output_file
                    .trim_end_matches(".nif")
                    .trim_end_matches(".NIF")
            );
            if let Err(error) = self
                .session
                .tri_file_with_zaps(&zaps_big)
                .write(&output_dir.join(&tri_name))
            {
                cleanup(&temp_dir);
                return Err(format!("write TRI failed: {error}"));
            }
        }
        let mut first_person_model: Option<String> = None;
        let mut first_person_staged: Option<PathBuf> = None;
        let fp_input = dialog.first_person.trim();
        if !fp_input.is_empty() {
            let fp_source = expand_path(fp_input);
            if !fp_source.is_file() {
                cleanup(&temp_dir);
                return Err(format!("first-person NIF not found: {}", fp_source.display()));
            }
            let base_stem = set
                .output_file
                .trim_end_matches(".nif")
                .trim_end_matches(".NIF");
            let fp_name = format!("{base_stem}_1st.nif");
            let fp_dest = output_dir.join(&fp_name);
            if let Err(error) = modsmith_studio::morph::morph_first_person_nif(
                &self.session,
                false,
                &fp_source,
                &fp_dest,
            ) {
                cleanup(&temp_dir);
                return Err(format!("first-person morph failed: {error}"));
            }
            let rel_dir_no_meshes = if output_path.eq_ignore_ascii_case("meshes") {
                String::new()
            } else if path_under_meshes {
                output_path[7..].trim_matches('/').to_owned()
            } else {
                String::new()
            };
            first_person_model = Some(if rel_dir_no_meshes.is_empty() {
                fp_name.clone()
            } else {
                format!("{rel_dir_no_meshes}/{fp_name}")
            });
            first_person_staged = Some(fp_dest);
        }
        let mut plugin_filename: Option<String> = None;
        if !craft_name.is_empty() {
            let filename = safe_plugin_name(&craft_name);
            let rel_dir_no_meshes = if output_path.eq_ignore_ascii_case("meshes") {
                String::new()
            } else {
                output_path[7..].trim_matches('/').to_owned()
            };
            let first_model = &variants[0].1;
            let mesh_relative = if rel_dir_no_meshes.is_empty() {
                first_model.clone()
            } else {
                format!("{rel_dir_no_meshes}/{first_model}")
            };
            let mut spec = modsmith_studio::plugin::ClothingPluginSpec::new(&craft_name, mesh_relative);
            spec.first_person_male = first_person_model.clone();
            spec.light = filename.to_ascii_lowercase().ends_with(".esl");
            spec.author = Some("ModSmith".to_owned());
            spec.description = Some("Craftable clothing generated by ModSmith Studio".to_owned());
            let plugin_path = staged_root.join(&filename);
            if let Err(error) = modsmith_studio::plugin::write_clothing_plugin(&plugin_path, &spec) {
                cleanup(&temp_dir);
                return Err(format!("plugin generation failed: {error}"));
            }
            plugin_filename = Some(filename);
        }
        if dialog.bundle_textures {
            let mut search_dirs = self.args.texture_dirs.clone();
            let mut ancestor = self.project_dir.clone();
            for _ in 0..4 {
                search_dirs.push(ancestor.clone());
                let Some(parent) = ancestor.parent() else {
                    break;
                };
                ancestor = parent.to_path_buf();
            }
            let big_nif = output_dir.join(&variants[0].1);
            let mut sources = vec![big_nif];
            if let Some(fp) = &first_person_staged {
                sources.push(fp.clone());
            }
            for source in sources {
                if let Err(error) = modsmith_studio::assets::bundle_nif_textures(
                    &source,
                    &staged_root,
                    &search_dirs,
                    &self.args.texture_ba2s,
                ) {
                    cleanup(&temp_dir);
                    return Err(format!("texture bundling failed: {error}"));
                }
            }
        }
        let mut files = Vec::new();
        collect_files_recursive(&staged_root, &staged_root, &mut files);
        files.sort();
        if files.is_empty() {
            cleanup(&temp_dir);
            return Err("nothing was built".to_owned());
        }
        let zip_path = temp_dir.join("gui-build.zip");
        let zip_result = (|| -> Result<(), String> {
            let file = std::fs::File::create(&zip_path).map_err(|e| e.to_string())?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for rel in &files {
                writer
                    .start_file(format!("Data/{rel}"), options)
                    .map_err(|e| e.to_string())?;
                let mut source = std::fs::File::open(staged_root.join(rel)).map_err(|e| e.to_string())?;
                std::io::copy(&mut source, &mut writer).map_err(|e| e.to_string())?;
            }
            writer.finish().map_err(|e| e.to_string())?;
            Ok(())
        })();
        if let Err(error) = zip_result {
            cleanup(&temp_dir);
            return Err(format!("zip failed: {error}"));
        }
        let store = Store::open_default().map_err(|e| e.to_string())?;
        let outcome = store
            .add_archive(&zip_path, Some(&mod_name))
            .map_err(|e| e.to_string())?;
        let record = store
            .set_category(&outcome.record.id, Some("OUTFITS & APPEARANCE"))
            .map_err(|e| e.to_string())?;
        let mut enabled_note = String::new();
        let profile = dialog.profile.trim();
        if !profile.is_empty() {
            if let Err(error) = store.enable_mod(profile, &record.id) {
                cleanup(&temp_dir);
                return Err(format!(
                    "mod {} built, but enabling in profile '{}' failed: {}",
                    record.id, profile, error
                ));
            }
            enabled_note = format!(", enabled in profile '{profile}'");
        }
        cleanup(&temp_dir);
        Ok(format!(
            "built mod {} '{}' ({} file(s)){}{}",
            record.id,
            record.name,
            files.len(),
            plugin_filename
                .as_ref()
                .map(|name| format!(", plugin {name}"))
                .unwrap_or_default(),
            enabled_note
        ))
    }

    fn execute_build_dialog(&mut self) {
        match self.do_build_mod() {
            Ok(message) => {
                self.build_dialog = None;
                self.status = message;
            }
            Err(error) => {
                if let Some(dialog) = &mut self.build_dialog {
                    dialog.message = error;
                }
            }
        }
    }

    fn open_batch_dialog(&mut self) {
        self.workspace = Workspace::Studio;
        self.menu_open = false;
        self.settings_open = false;
        self.ensure_profiles_loaded();
        if !self.project_dir.join("SliderSets").is_dir() {
            self.status =
                "batch build needs a BodySlide project directory (File > Open first)".to_owned();
            return;
        }
        self.batch_dialog = Some(BatchDialog {
            selected: 0,
            // Blank = build all outfits with the slider values currently
            // shown in Studio. Type a preset name for a saved preset, or
            // "-" for raw slider defaults.
            preset: String::new(),
            filter: String::new(),
            mod_name: "Studio Batch".to_owned(),
            output_dir: String::new(),
            first_person_nif: String::new(),
            first_person_raw: false,
            profile: String::new(),
            conflict: 0,
            message: String::new(),
            busy: false,
        });
        if let Ok(mut progress) = self.batch_progress.lock() {
            *progress = BatchUiProgress::default();
        }
        if let Ok(mut result) = self.batch_result.lock() {
            *result = None;
        }
    }

    fn execute_batch_dialog(&mut self) {
        let Some(dialog) = self.batch_dialog.clone() else {
            return;
        };
        if dialog.busy {
            return;
        }
        let preset_input = dialog.preset.trim().to_owned();
        let filter = dialog.filter.trim().to_owned();
        let mod_name = dialog.mod_name.trim().to_owned();
        let output_raw = dialog.output_dir.trim().to_owned();
        let first_person_raw_path = dialog.first_person_nif.trim().to_owned();
        let first_person_source = if first_person_raw_path.is_empty() {
            None
        } else {
            Some(expand_path(&first_person_raw_path))
        };
        let first_person_raw = dialog.first_person_raw;
        let profile_name = dialog.profile.trim().to_owned();
        let policy = BATCH_CONFLICT_POLICIES[dialog.conflict.min(3)].to_owned();
        if mod_name.is_empty() && output_raw.is_empty() {
            if let Some(dialog) = self.batch_dialog.as_mut() {
                dialog.message = "provide a mod name and/or an output directory".to_owned();
            }
            return;
        }
        if !profile_name.is_empty() && mod_name.is_empty() {
            if let Some(dialog) = self.batch_dialog.as_mut() {
                dialog.message =
                    "enabling a profile requires a mod name (packaged store mod)".to_owned();
            }
            return;
        }
        let temp_dir = std::env::temp_dir().join(format!(
            "modsmith-gui-batch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let setup = (|| -> Result<(Vec<PathBuf>, Option<String>, String, PathBuf), String> {
            std::fs::create_dir_all(&temp_dir).map_err(|error| error.to_string())?;
            let mut preset_files = Vec::new();
            let mut preset_name: Option<String> = None;
            let mut preset_label = "slider defaults".to_owned();
            if preset_input.eq_ignore_ascii_case("defaults") || preset_input == "-" {
                // Explicit slider defaults (no preset file).
            } else if preset_input.is_empty() {
                if self.session.slider_count() > 0 {
                    let (big_values, small_values) = self.session.values_snapshot();
                    let set = self.session.set();
                    let mut values = Vec::new();
                    for (index, slider) in set.sliders.iter().enumerate() {
                        if let Some(value) = big_values.get(index) {
                            values.push((slider.name.clone(), *value, "big".to_owned()));
                        }
                        if set.gen_weights
                            && let Some(value) = small_values.get(index)
                        {
                            values.push((slider.name.clone(), *value, "small".to_owned()));
                        }
                    }
                    if !values.is_empty() {
                        let current = slider::Preset {
                            name: "Current Studio sliders".to_owned(),
                            set: set.name.clone(),
                            values,
                        };
                        let preset_path = temp_dir.join("batch-current-sliders.xml");
                        slider::write_presets_file(&preset_path, std::slice::from_ref(&current))
                            .map_err(|error| error.to_string())?;
                        preset_files.push(preset_path);
                        preset_name = Some(current.name.clone());
                        preset_label =
                            format!("current Studio sliders ({} value(s))", current.values.len());
                    }
                }
            } else {
                let Some(found) = self
                    .presets
                    .iter()
                    .find(|preset| preset.name.eq_ignore_ascii_case(&preset_input))
                else {
                    return Err(format!(
                        "preset '{}' not found in loaded presets (use File > Load Preset... or leave blank for current Studio sliders; \"-\" for defaults)",
                        preset_input
                    ));
                };
                let preset_path = temp_dir.join("batch-preset.xml");
                slider::write_presets_file(&preset_path, std::slice::from_ref(found))
                    .map_err(|error| error.to_string())?;
                preset_files.push(preset_path);
                preset_name = Some(preset_input.clone());
                preset_label = format!("named preset '{}'", preset_input);
            }
            let build_root = if output_raw.is_empty() {
                temp_dir.join("out")
            } else {
                expand_path(&output_raw)
            };
            std::fs::create_dir_all(&build_root).map_err(|error| error.to_string())?;
            Ok((preset_files, preset_name, preset_label, build_root))
        })();
        let (preset_files, preset_name, preset_label, build_root) = match setup {
            Ok(setup) => setup,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&temp_dir);
                if let Some(dialog) = self.batch_dialog.as_mut() {
                    dialog.message = error;
                }
                return;
            }
        };
        if let Some(dialog) = self.batch_dialog.as_mut() {
            dialog.busy = true;
            dialog.message.clear();
        }
        self.status = "batch build running...".to_owned();
        if let Ok(mut progress) = self.batch_progress.lock() {
            *progress = BatchUiProgress {
                current_set: Some("project sets preparing...".to_owned()),
                ..BatchUiProgress::default()
            };
        }
        if let Ok(mut result) = self.batch_result.lock() {
            *result = None;
        }
        let progress_slot = self.batch_progress.clone();
        let result_slot = self.batch_result.clone();
        let project_dir = self.project_dir.clone();
        let filter_value = (!filter.is_empty()).then_some(filter.clone());
        let output_raw_note = output_raw.clone();
        std::thread::spawn(move || {
            let outcome = (|| -> Result<BatchUiOutcome, String> {
                let report = modsmith_studio::batch::batch_build_with_progress(
                    &project_dir,
                    preset_name.as_deref(),
                    &preset_files,
                    &[],
                    filter_value.as_deref(),
                    &[],
                    &[],
                    &policy,
                    &build_root,
                    first_person_source.as_deref(),
                    first_person_raw,
                    |progress| {
                        if let Ok(mut state) = progress_slot.lock() {
                            *state = BatchUiProgress {
                                completed: progress.completed,
                                total: progress.total,
                                current_set: progress.current_set,
                                built: progress.built,
                                skipped: progress.skipped,
                                failed: progress.failed,
                            };
                        }
                    },
                )
                .map_err(|error| error.to_string())?;
                if report.files.is_empty() {
                    return Err(format!(
                        "batch built 0/{} set(s): {} skipped, {} failed, {} conflict group(s); try conflict policy 'first'/'last' or set filter",
                        report.selected,
                        report.skipped,
                        report.failed,
                        report.conflicts.len()
                    ));
                }
                let mut installed_note = String::new();
                let mut installed_mod = false;
                if !mod_name.is_empty() {
                    if let Ok(mut state) = progress_slot.lock() {
                        state.completed = state.total;
                        state.current_set = Some("packaging and adding mod to store...".to_owned());
                    }
                    let zip_path = temp_dir.join("batch.zip");
                    let file =
                        std::fs::File::create(&zip_path).map_err(|error| error.to_string())?;
                    let mut writer = zip::ZipWriter::new(file);
                    let options = zip::write::SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated);
                    for rel in &report.files {
                        writer
                            .start_file(format!("Data/{rel}"), options)
                            .map_err(|error| error.to_string())?;
                        let source_path = build_root.join(rel);
                        let mut source =
                            std::fs::File::open(&source_path).map_err(|error| error.to_string())?;
                        std::io::copy(&mut source, &mut writer)
                            .map_err(|error| error.to_string())?;
                    }
                    writer.finish().map_err(|error| error.to_string())?;
                    let store = Store::open_default().map_err(|error| error.to_string())?;
                    let outcome = store
                        .add_archive(&zip_path, Some(&mod_name))
                        .map_err(|error| error.to_string())?;
                    let record = store
                        .set_category(&outcome.record.id, Some("OUTFITS & APPEARANCE"))
                        .map_err(|error| error.to_string())?;
                    if !profile_name.is_empty() {
                        let profile = store
                            .load_profile(&profile_name)
                            .map_err(|error| error.to_string())?;
                        if !matches!(profile.game.as_str(), "fo4" | "cp2077") {
                            return Err(format!(
                                "profile '{}' has unsupported game '{}' for batch build",
                                profile_name, profile.game
                            ));
                        }
                        store
                            .enable_mod_last(&profile_name, &record.id)
                            .map_err(|error| error.to_string())?;
                        installed_note = format!(
                            ", installed mod {} '{}' ({} file(s)), enabled last in OUTFITS & APPEARANCE of '{}'",
                            record.id,
                            record.name,
                            record.files.len(),
                            profile_name
                        );
                    } else {
                        installed_note = format!(
                            ", installed mod {} '{}' ({} file(s))",
                            record.id,
                            record.name,
                            record.files.len()
                        );
                    }
                    installed_mod = true;
                }
                let output_note = if output_raw_note.is_empty() {
                    String::new()
                } else {
                    format!(", output {}", build_root.display())
                };
                Ok(BatchUiOutcome {
                    message: format!(
                        "batch built {}/{} set(s) with {}: {} file(s), {} skipped, {} failed, {} conflict group(s){}{}",
                        report.built,
                        report.selected,
                        preset_label,
                        report.files.len(),
                        report.skipped,
                        report.failed,
                        report.conflicts.len(),
                        installed_note,
                        output_note
                    ),
                    installed_mod,
                })
            })();
            let _ = std::fs::remove_dir_all(&temp_dir);
            if let Ok(mut slot) = result_slot.lock() {
                *slot = Some(outcome);
            }
        });
    }

    fn poll_batch_result(&mut self) {
        let result = self
            .batch_result
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(result) = result {
            match result {
                Ok(outcome) => {
                    self.batch_dialog = None;
                    if outcome.installed_mod {
                        self.refresh_mods();
                    }
                    self.status = outcome.message;
                }
                Err(error) => {
                    if let Some(dialog) = self.batch_dialog.as_mut() {
                        dialog.busy = false;
                        dialog.message = error;
                    }
                    self.status = "batch build failed".to_owned();
                }
            }
        }
    }

    fn handle_batch_dialog_click(
        &mut self,
        x: f32,
        y: f32,
        state_width: f32,
        state_height: f32,
    ) {
        if self
            .batch_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.busy)
        {
            return;
        }
        let width = (state_width - 80.0)
            .clamp(440.0, 800.0)
            .min((state_width - 12.0).max(300.0));
        let height = (state_height - 60.0)
            .clamp(340.0, 430.0)
            .min((state_height - 12.0).max(280.0));
        let dx = (state_width - width) * 0.5;
        let dy = (state_height - height) * 0.5;
        if x < dx || x > dx + width || y < dy || y > dy + height {
            return;
        }
        let row_height = 29.0_f32;
        for index in 0..BATCH_FIELD_COUNT {
            let row_y = dy + 54.0 + index as f32 * row_height;
            if y >= row_y - 2.0 && y <= row_y + row_height - 3.0 {
                match index {
                    8 => self.execute_batch_dialog(),
                    9 => {
                        self.batch_dialog = None;
                        self.status = "batch build cancelled".to_owned();
                    }
                    _ => {
                        if let Some(dialog) = self.batch_dialog.as_mut() {
                            dialog.selected = index;
                            dialog.message.clear();
                        }
                    }
                }
                return;
            }
        }
    }

    fn open_material_swap_dialog(&mut self) -> bool {
        self.menu_open = false;
        self.settings_open = false;
        self.ensure_profiles_loaded();
        if !self.studio_tools_available() {
            let game = self
                .profiles
                .get(self.selected_profile)
                .map(|profile| profile.game.as_str())
                .unwrap_or("?");
            let message = format!(
                "Material Swap is only available for Fallout 4 profiles (selected profile is '{game}')"
            );
            if self.workspace == Workspace::Mods {
                self.mods_status = message.clone();
            }
            self.status = message;
            return false;
        }
        let opened_from_mods = self.workspace == Workspace::Mods;
        let target: Option<(PathBuf, String, String, String, String, bool)> = (|| {
            if opened_from_mods
                && let Some(mod_id) = self.selected_mod.clone()
            {
                let store = Store::open_default().ok()?;
                let record = store.load_mod(&mod_id).ok()?;
                let root = store.mod_root(&mod_id);
                if let Some((nif, mesh_path)) = find_mod_main_nif(&root) {
                    let category = record.category.clone().unwrap_or_else(|| {
                        if mesh_path.to_ascii_lowercase().contains("weapon") {
                            "WEAPONS & ARMOR".to_owned()
                        } else {
                            "OUTFITS & APPEARANCE".to_owned()
                        }
                    });
                    return Some((
                        nif,
                        mesh_path.clone(),
                        format!("Mod: {} ({})", record.name, mesh_path),
                        record.name,
                        category,
                        false,
                    ));
                }
            }
            if !self.session.set().shapes.is_empty() && self.session.source_nif().is_file() {
                let set = self.session.set();
                let out_dir = set.output_path.trim().replace('\\', "/");
                let out_dir = out_dir.trim_matches('/');
                let file = set.output_file.trim().trim_end_matches(".nif").trim_end_matches(".NIF");
                let raw = if out_dir.is_empty() {
                    format!("{file}.nif")
                } else {
                    format!("{out_dir}/{file}.nif")
                };
                let mesh_path = materials::normalize_mesh_path(&raw).unwrap_or_else(|_| {
                    let mut safe: String = set
                        .name
                        .chars()
                        .map(|ch| if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') { ch } else { '_' })
                        .collect();
                    if safe.is_empty() {
                        safe = "Outfit".to_owned();
                    }
                    format!("Meshes/Armor/ModSmith/{safe}.nif")
                });
                return Some((
                    self.session.source_nif().to_path_buf(),
                    mesh_path,
                    format!("Studio: {} ({} shape(s))", set.name, set.shapes.len()),
                    set.name.clone(),
                    "OUTFITS & APPEARANCE".to_owned(),
                    true,
                ));
            }
            None
        })();
        let Some((target_nif, mesh_path, mut target_label, mod_base_name, category, studio_target)) = target else {
            self.workspace = Workspace::Materials;
            self.material_dialog = None;
            let message = "select an outfit/weapon mod in Mods and click Materials..., or open a Studio outfit and choose File > Material Swap...";
            self.mods_status = message.to_owned();
            self.status = message.to_owned();
            return false;
        };
        let raw_slots = match materials::inspect_nif_materials(&target_nif) {
            Ok(slots) => slots,
            Err(error) => {
                let message = format!("Material Swap: cannot inspect {}: {error}", target_nif.display());
                if self.workspace == Workspace::Mods {
                    self.mods_status = message.clone();
                }
                self.status = message;
                return false;
            }
        };
        if raw_slots.is_empty() {
            let message = "Material Swap: target NIF has no shapes";
            if self.workspace == Workspace::Mods {
                self.mods_status = message.to_owned();
            }
            self.status = message.to_owned();
            return false;
        }
        let material_roots = collect_gui_material_roots(&self.args.material_roots, &target_nif);
        let library = materials::scan_materials(&material_roots);
        let resolver = build_gui_material_resolver(
            &material_roots,
            &self.args.texture_dirs,
            &target_nif,
            &self.args.texture_ba2s,
        );
        let mut slots: Vec<MaterialSlotUi> = Vec::new();
        for raw in &raw_slots {
            let key = raw
                .normalized_material
                .clone()
                .unwrap_or_else(|| format!("shape:{}", raw.shape.to_ascii_lowercase()));
            if let Some(existing) = slots.iter_mut().find(|slot| slot.key.eq_ignore_ascii_case(&key)) {
                if !existing
                    .shapes
                    .iter()
                    .any(|shape| shape.eq_ignore_ascii_case(&raw.shape))
                {
                    existing.shapes.push(raw.shape.clone());
                }
                continue;
            }
            let swatch = resolver
                .as_ref()
                .and_then(|resolver| {
                    let from_material = raw
                        .normalized_material
                        .as_ref()
                        .and_then(|normalized| {
                            library
                                .iter()
                                .find(|entry| entry.data_path.eq_ignore_ascii_case(normalized))
                        })
                        .and_then(|entry| materials::material_swatch(entry, resolver));
                    from_material.or_else(|| {
                        raw.texture_paths.iter().find_map(|path| {
                            materials::normalize_texture_path(path).and_then(|normalized| {
                                materials::texture_swatch(&normalized, resolver)
                            })
                        })
                    })
                })
                .unwrap_or_else(|| materials::fallback_swatch(&key));
            slots.push(MaterialSlotUi {
                key,
                shapes: vec![raw.shape.clone()],
                material: raw.material.clone(),
                normalized_material: raw.normalized_material.clone(),
                swatch,
                replacement: None,
                replacement_preview: None,
            });
        }
        let mut preview_meshes: Vec<Mesh> = Vec::new();
        let mut preview_extra_textures: Vec<LoadedTexture> = Vec::new();
        let mut shape_original_textures: HashMap<String, usize> = HashMap::new();
        if !studio_target {
            if let Ok(nif) = NifFile::open(&target_nif) {
                for index in 0..nif.shape_count() {
                    if let Ok(mesh) = nif.shape_mesh(index) {
                        preview_meshes.push(mesh);
                    }
                }
            }
            if let Some(resolver) = resolver.as_ref() {
                for raw in &raw_slots {
                    let key = raw.shape.to_ascii_lowercase();
                    if shape_original_textures.contains_key(&key) {
                        continue;
                    }
                    if let Some(texture) = load_nif_preview_texture(&raw.texture_paths, resolver) {
                        let index = preview_extra_textures.len();
                        preview_extra_textures.push(texture);
                        shape_original_textures.insert(key, index);
                    }
                }
            }
        }
        let extra_targets = if studio_target {
            Vec::new()
        } else {
            let material_paths: Vec<String> = raw_slots
                .iter()
                .filter_map(|slot| slot.normalized_material.clone())
                .collect();
            materials::find_material_sibling_nifs(&target_nif, &mesh_path, &material_paths)
        };
        if !extra_targets.is_empty() {
            target_label.push_str(&format!(" + {} sibling NIF(s)", extra_targets.len()));
        }
        let selected_profile = self.profiles.get(self.selected_profile);
        let install_profile = selected_profile
            .filter(|profile| profile.game == "fo4")
            .map(|profile| profile.name.clone())
            .or_else(|| {
                self.profiles
                    .iter()
                    .find(|profile| profile.game == "fo4")
                    .map(|profile| profile.name.clone())
            });
        let mut dialog = MaterialSwapDialog {
            target_label,
            target_nif,
            mesh_path,
            mod_base_name,
            category,
            studio_target,
            extra_targets,
            slots,
            selected_slot: 0,
            slot_scroll: 0,
            library,
            filtered: Vec::new(),
            filter: String::new(),
            selected_material: None,
            library_scroll: 0,
            focus: MaterialFocus::Slots,
            enable_in_profile: install_profile.is_some(),
            install_profile,
            workbench_mode: false,
            override_armor: None,
            message: String::new(),
            resolver,
            library_swatches: HashMap::new(),
            preview_meshes,
            preview_extra_textures,
            preview_texture_cache: HashMap::new(),
            shape_original_textures,
        };
        refresh_material_filter(&mut dialog);
        if dialog.library.is_empty() {
            dialog.message = "No .bgsm/.bgem materials found (add --material-root <mod/Data dir>)".to_owned();
        }
        self.material_dialog = Some(dialog);
        self.material_preview_revision = self.material_preview_revision.wrapping_add(1).max(1);
        self.workspace = Workspace::Materials;
        true
    }

    fn assign_material_to_selected_slot(&mut self, library_index: usize) {
        let mut need_load: Option<(materials::MaterialEntry, String)> = None;
        let mut selected_slot = 0usize;
        if let Some(dialog) = self.material_dialog.as_mut() {
            selected_slot = dialog.selected_slot;
            let Some(entry) = dialog.library.get(library_index).cloned() else {
                return;
            };
            let key = format!("{}|{}", entry.data_path, entry.source_label);
            let cached_preview = dialog.preview_texture_cache.get(&key).copied();
            if cached_preview.is_none() {
                need_load = Some((entry, key));
            }
            if let Some(slot) = dialog.slots.get_mut(dialog.selected_slot) {
                slot.replacement = Some(library_index);
                slot.replacement_preview = cached_preview.flatten();
                dialog.message.clear();
            }
        }
        if let Some((entry, key)) = need_load {
            let loaded = self
                .material_dialog
                .as_ref()
                .and_then(|dialog| dialog.resolver.as_ref())
                .and_then(|resolver| load_material_preview_texture(&entry, resolver));
            if let Some(dialog) = self.material_dialog.as_mut() {
                let index = match loaded {
                    Some(texture) => {
                        let index = dialog.preview_extra_textures.len();
                        dialog.preview_extra_textures.push(texture);
                        Some(index)
                    }
                    None => None,
                };
                dialog.preview_texture_cache.insert(key, index);
                if let Some(slot) = dialog.slots.get_mut(selected_slot) {
                    slot.replacement_preview = index;
                }
                if index.is_none() && dialog.message.is_empty() {
                    dialog.message = format!(
                        "preview texture for '{}' unavailable (missing/unsupported); swatch shown",
                        entry.name
                    );
                }
            }
        }
        self.material_preview_revision = self.material_preview_revision.wrapping_add(1).max(1);
    }

    fn clear_material_assignments(&mut self) {
        if let Some(dialog) = self.material_dialog.as_mut() {
            for slot in &mut dialog.slots {
                slot.replacement = None;
                slot.replacement_preview = None;
            }
            dialog.message = "material swap assignments cleared".to_owned();
        }
        self.material_preview_revision = self.material_preview_revision.wrapping_add(1).max(1);
    }

    fn ensure_material_dialog_swatches(&mut self, state: &WindowState) {
        if self.workspace != Workspace::Materials {
            return;
        }
        let layout = material_dialog_layout(state.width, state.height);
        let Some(dialog) = self.material_dialog.as_ref() else {
            return;
        };
        let Some(resolver) = dialog.resolver.as_ref() else {
            return;
        };
        let end = (dialog.library_scroll + layout.library_rows).min(dialog.filtered.len());
        let mut pending: Vec<(String, materials::MaterialEntry)> = Vec::new();
        for position in dialog.library_scroll..end {
            let Some(&library_index) = dialog.filtered.get(position) else {
                continue;
            };
            let Some(entry) = dialog.library.get(library_index) else {
                continue;
            };
            let key = format!("{}|{}", entry.data_path, entry.source_label);
            if !dialog.library_swatches.contains_key(&key) {
                pending.push((key, entry.clone()));
            }
        }
        for slot in &dialog.slots {
            let Some(library_index) = slot.replacement else {
                continue;
            };
            let Some(entry) = dialog.library.get(library_index) else {
                continue;
            };
            let key = format!("{}|{}", entry.data_path, entry.source_label);
            if !dialog.library_swatches.contains_key(&key)
                && !pending.iter().any(|(existing, _)| existing == &key)
            {
                pending.push((key, entry.clone()));
            }
        }
        if pending.is_empty() {
            return;
        }
        let computed: Vec<(String, Vec<[u8; 3]>)> = pending
            .into_iter()
            .map(|(key, entry)| {
                let grid = materials::material_swatch(&entry, resolver)
                    .unwrap_or_else(|| materials::fallback_swatch(&entry.data_path));
                (key, grid)
            })
            .collect();
        if let Some(dialog) = self.material_dialog.as_mut() {
            for (key, grid) in computed {
                dialog.library_swatches.insert(key, grid);
            }
        }
    }

    fn build_material_preview_data(&self) -> Option<MaterialPreviewData> {
        let dialog = self.material_dialog.as_ref()?;
        let mut replacements: HashMap<String, usize> = HashMap::new();
        for slot in &dialog.slots {
            if let Some(extra_index) = slot.replacement_preview {
                for shape in &slot.shapes {
                    replacements.insert(shape.to_ascii_lowercase(), extra_index);
                }
            }
        }
        let outfit_meshes = if dialog.studio_target {
            self.current_meshes()
        } else {
            Vec::new()
        };
        let mannequin_meshes = if dialog.studio_target {
            self.mannequin_meshes(true)
        } else {
            Vec::new()
        };
        let groups: Vec<(&[Mesh], &HashMap<String, usize>, bool)> = if dialog.studio_target {
            vec![
                (outfit_meshes.as_slice(), &self.shape_textures, false),
                (mannequin_meshes.as_slice(), &self.mannequin_textures, false),
            ]
        } else {
            vec![(
                dialog.preview_meshes.as_slice(),
                &dialog.shape_original_textures,
                true,
            )]
        };
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut ranges = Vec::new();
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for (meshes, base_map, base_extra) in groups {
            for mesh in meshes {
                let shape_key = mesh.name.to_ascii_lowercase();
                let texture_ref = if let Some(&extra_index) = replacements.get(&shape_key) {
                    Some(PreviewTexRef::Extra(extra_index))
                } else {
                    base_map.get(&shape_key).copied().map(|index| {
                        if base_extra {
                            PreviewTexRef::Extra(index)
                        } else {
                            PreviewTexRef::Base(index)
                        }
                    })
                };
                let has_alpha = match texture_ref {
                    Some(PreviewTexRef::Base(index)) => self
                        .textures
                        .get(index)
                        .is_some_and(|texture| texture.has_alpha),
                    Some(PreviewTexRef::Extra(index)) => dialog
                        .preview_extra_textures
                        .get(index)
                        .is_some_and(|texture| texture.has_alpha),
                    None => false,
                };
                let has_uv = mesh.uvs.len() == mesh.positions.len();
                let use_texture = self.show_textures && texture_ref.is_some() && has_uv;
                let base_index = vertices.len() as u32;
                let first_index = indices.len() as u32;
                for (vertex_index, position) in mesh.positions.iter().enumerate() {
                    let normal = mesh
                        .normals
                        .get(vertex_index)
                        .copied()
                        .unwrap_or([0.0, 0.0, 1.0]);
                    let uv = if has_uv {
                        mesh.uvs[vertex_index]
                    } else {
                        [0.0, 0.0]
                    };
                    vertices.push(MeshVertex {
                        position: *position,
                        normal,
                        weight: 0.0,
                        uv,
                        textured: if use_texture {
                            if self.alpha_cutout && has_alpha {
                                2.0
                            } else {
                                1.0
                            }
                        } else {
                            0.0
                        },
                    });
                    let point = Vec3::from(*position);
                    min = min.min(point);
                    max = max.max(point);
                }
                indices.extend(mesh.indices.iter().map(|index| index + base_index));
                if !mesh.indices.is_empty() {
                    ranges.push(PreviewDrawRange {
                        first_index,
                        index_count: mesh.indices.len() as u32,
                        texture: if use_texture { texture_ref } else { None },
                    });
                }
            }
        }
        if vertices.is_empty() || indices.is_empty() || !min.is_finite() || !max.is_finite() {
            return None;
        }
        let center = (min + max) * 0.5;
        let radius = ((max - min).length() * 0.5).max(1e-3);
        Some(MaterialPreviewData {
            vertices,
            indices,
            ranges,
            center,
            radius,
        })
    }

    fn prepare_material_preview(&mut self, state: &mut WindowState) -> Option<MaterialPreviewRender> {
        if self.workspace != Workspace::Materials {
            return None;
        }
        let layout = material_dialog_layout(state.width, state.height);
        let preview_data = self.build_material_preview_data()?;
        let MaterialPreviewData {
            vertices,
            indices,
            ranges,
            center,
            radius,
        } = preview_data;
        let revision = self.material_preview_revision;
        if revision != state.preview_uploaded_revision {
            if vertices.len() > state.preview_vertex_capacity {
                let capacity = (vertices.len() * 2).max(65536);
                state.preview_vertex_buffer = state.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("material preview vertices"),
                    size: (capacity * std::mem::size_of::<MeshVertex>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                state.preview_vertex_capacity = capacity;
            }
            if indices.len() > state.preview_index_capacity {
                let capacity = (indices.len() * 2).max(262144);
                state.preview_index_buffer = state.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("material preview indices"),
                    size: (capacity * std::mem::size_of::<u32>()) as u64,
                    usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                state.preview_index_capacity = capacity;
            }
            state
                .gpu
                .queue
                .write_buffer(&state.preview_vertex_buffer, 0, bytemuck::cast_slice(&vertices));
            state
                .gpu
                .queue
                .write_buffer(&state.preview_index_buffer, 0, bytemuck::cast_slice(&indices));
            let mut built = Vec::new();
            if let Some(dialog) = self.material_dialog.as_ref() {
                for loaded in &dialog.preview_extra_textures {
                    let (texture, view, group) = create_texture_bind_group(
                        &state.gpu.device,
                        &state.gpu.queue,
                        &state.gpu.mesh.bind_group_layout,
                        &state.gpu.mesh.uniform_buffer,
                        &state.gpu.mesh.preview_sampler,
                        Some(loaded),
                    );
                    built.push((texture, view, group));
                }
            }
            state.preview_texture_bind_groups.clear();
            state._preview_texture_objects.clear();
            state._preview_texture_views.clear();
            for (texture, view, group) in built {
                state._preview_texture_objects.push(texture);
                state._preview_texture_views.push(view);
                state.preview_texture_bind_groups.push(group);
            }
            state.preview_uploaded_revision = revision;
        }
        let model = Mat4::from_scale(Vec3::splat(1.0 / radius))
            * Mat4::from_rotation_y(std::f32::consts::PI - 0.32)
            * Mat4::from_rotation_x(0.10)
            * Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2)
            * Mat4::from_translation(-center);
        let (rx, ry, rw, rh) = layout.preview_rect;
        let aspect = (rw / rh.max(1.0)).max(0.1);
        let eye = Vec3::new(0.0, 0.0, 2.6);
        let look = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let projection = Mat4::perspective_rh(45f32.to_radians(), aspect, 0.05, 40.0);
        let center_x = 2.0 * (rx + rw * 0.5) / state.width.max(1.0) - 1.0;
        let center_y = 1.0 - 2.0 * (ry + rh * 0.5) / state.height.max(1.0);
        let scale_x = rw / state.width.max(1.0);
        let scale_y = rh / state.height.max(1.0);
        let remap = Mat4::from_cols(
            Vec4::new(scale_x, 0.0, 0.0, 0.0),
            Vec4::new(0.0, scale_y, 0.0, 0.0),
            Vec4::new(0.0, 0.0, 1.0, 0.0),
            Vec4::new(center_x, center_y, 0.0, 1.0),
        );
        let mvp = remap * projection * look * model;
        Some(MaterialPreviewRender {
            mvp,
            model,
            ranges,
            rect: layout.preview_rect,
        })
    }

    fn apply_material_dialog(&mut self, _state: &mut WindowState) {
        let result: Result<(String, bool), String> = (|| {
            let dialog = self
                .material_dialog
                .as_ref()
                .ok_or_else(|| "material dialog is not open".to_owned())?;
            let mut assignments = Vec::new();
            let mut entries: Vec<materials::MaterialEntry> = Vec::new();
            for slot in &dialog.slots {
                let Some(library_index) = slot.replacement else {
                    continue;
                };
                let Some(entry) = dialog.library.get(library_index) else {
                    continue;
                };
                if !entries.iter().any(|existing: &materials::MaterialEntry| {
                    existing
                        .data_path
                        .eq_ignore_ascii_case(&entry.data_path)
                }) {
                    entries.push(entry.clone());
                }
                if let Some(normalized) = &slot.normalized_material {
                    assignments.push(materials::MaterialAssignment {
                        select: normalized.clone(),
                        replacement: entry.data_path.clone(),
                    });
                } else {
                    for shape in &slot.shapes {
                        assignments.push(materials::MaterialAssignment {
                            select: shape.clone(),
                            replacement: entry.data_path.clone(),
                        });
                    }
                }
            }
            if assignments.is_empty() {
                return Err("click a material on the right for at least one slot first".to_owned());
            }
            let resolver = dialog
                .resolver
                .as_ref()
                .ok_or_else(|| "no asset resolver available for material textures".to_owned())?;
            let first_name = entries
                .first()
                .map(|entry| entry.name.clone())
                .unwrap_or_else(|| "Material".to_owned());
            let base = dialog.mod_base_name.trim();
            let workbench_mode = dialog.workbench_mode;
            let mut mod_name = if base.is_empty() {
                format!("{first_name} {}", if workbench_mode { "Workbench Skin" } else { "Swap" })
            } else {
                format!("{base} - {first_name}")
            };
            if entries.len() > 1 {
                mod_name.push_str(&format!(" +{}", entries.len() - 1));
            }
            if workbench_mode {
                mod_name.push_str(" Workbench Skin");
            } else {
                mod_name.push_str(" Swap");
            }
            if mod_name.chars().count() > 80 {
                mod_name = mod_name.chars().take(80).collect();
            }
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let temp_dir = std::env::temp_dir().join(format!(
                "modsmith-gui-material-{}-{nonce}",
                std::process::id()
            ));
            std::fs::create_dir_all(&temp_dir).map_err(|error| error.to_string())?;
            let zip_path = temp_dir.join("material-swap.zip");
            let mut workbench_build: Option<materials::WorkbenchSwapBuildReport> = None;
            let mut static_build: Option<materials::MaterialSwapBuildReport> = None;
            if workbench_mode {
                let item_name = if base.is_empty() {
                    format!("{first_name} Workbench Outfit")
                } else {
                    format!("{base} ({first_name})")
                };
                let item_name: String = item_name.chars().take(64).collect();
                let skin_name: String = first_name.chars().take(64).collect();
                let mut spec = materials::WorkbenchSwapSpec::new(item_name.clone(), skin_name.clone());
                spec.attach_point_label = "Appearance".to_owned();
                spec.description = Some(format!(
                    "Dynamic Workbench material-swap skin for {first_name}"
                ));
                spec.armor_override = dialog.override_armor.clone();
                match materials::build_material_swap_workbench_zip(
                    &zip_path,
                    &dialog.target_nif,
                    &dialog.mesh_path,
                    &assignments,
                    &entries,
                    resolver,
                    true,
                    &spec,
                ) {
                    Ok(build) => workbench_build = Some(build),
                    Err(error) => {
                        let _ = std::fs::remove_dir_all(&temp_dir);
                        return Err(error.to_string());
                    }
                }
            } else {
                let mut targets = vec![materials::MaterialSwapTarget {
                    source_nif: dialog.target_nif.clone(),
                    mesh_path: dialog.mesh_path.clone(),
                }];
                targets.extend(dialog.extra_targets.iter().cloned());
                match materials::build_material_swap_zip_multi(
                    &zip_path,
                    &targets,
                    &assignments,
                    &entries,
                    resolver,
                    true,
                ) {
                    Ok(build) => static_build = Some(build),
                    Err(error) => {
                        let _ = std::fs::remove_dir_all(&temp_dir);
                        return Err(error.to_string());
                    }
                }
            }
            let store = match Store::open_default() {
                Ok(store) => store,
                Err(error) => {
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    return Err(error.to_string());
                }
            };
            if dialog.enable_in_profile
                && let Some(profile_name) = &dialog.install_profile
            {
                let profile = match store.load_profile(profile_name) {
                    Ok(profile) => profile,
                    Err(error) => {
                        let _ = std::fs::remove_dir_all(&temp_dir);
                        return Err(error.to_string());
                    }
                };
                if profile.game != "fo4" {
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    return Err(format!(
                        "material swaps need a Fallout 4 profile (profile '{}' is '{}')",
                        profile_name, profile.game
                    ));
                }
            }
            let outcome = match store.add_archive(&zip_path, Some(&mod_name)) {
                Ok(outcome) => outcome,
                Err(error) => {
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    return Err(error.to_string());
                }
            };
            let record = match store.set_category(&outcome.record.id, Some(&dialog.category)) {
                Ok(record) => record,
                Err(error) => {
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    return Err(error.to_string());
                }
            };
            let mut enabled_note = String::new();
            if dialog.enable_in_profile
                && let Some(profile_name) = &dialog.install_profile
            {
                if let Err(error) = store.enable_mod(profile_name, &record.id) {
                    let _ = std::fs::remove_dir_all(&temp_dir);
                    return Err(error.to_string());
                }
                enabled_note = format!(", enabled in '{profile_name}'");
            }
            let _ = std::fs::remove_dir_all(&temp_dir);
            let message = if let Some(build) = workbench_build {
                let missing_note = if build.missing_textures.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; {} texture(s) missing (not bundled)",
                        build.missing_textures.len()
                    )
                };
                let skin = build.plugin.workbench_skin.as_ref();
                let target_note = if let Some(armor) = &build.armor_override {
                    format!(
                        "existing ARMO {:08X}{} in {} (apply '{}' at the Armor Workbench, slot '{}'; keep '{}' enabled)",
                        armor.form_id,
                        armor
                            .editor_id
                            .as_deref()
                            .map(|id| format!(" ({id})"))
                            .unwrap_or_default(),
                        armor.source_plugin,
                        skin.map(|skin| skin.skin_name.as_str()).unwrap_or("Skin"),
                        skin.map(|skin| skin.attach_point_label.as_str()).unwrap_or("Appearance"),
                        armor.source_plugin
                    )
                } else {
                    format!(
                        "craft '{}' at a chemistry station, then apply '{}' at the Armor Workbench (slot '{}'); keep the source NIF mod enabled",
                        build.plugin.full_name,
                        skin.map(|skin| skin.skin_name.as_str()).unwrap_or("Skin"),
                        skin.map(|skin| skin.attach_point_label.as_str()).unwrap_or("Appearance")
                    )
                };
                let first_person_note = build
                    .first_person_male
                    .as_deref()
                    .map(|path| format!("; first-person model '{}'", path))
                    .unwrap_or_default();
                format!(
                    "workbench skin: installed mod {} '{}' (plugin {}, {} substitution(s), {} material(s), {} texture(s){}){}{}; {}",
                    record.id,
                    record.name,
                    build.plugin_file,
                    build.substitutions.len(),
                    build.materials.len(),
                    build.textures.len(),
                    missing_note,
                    enabled_note,
                    first_person_note,
                    target_note
                )
            } else {
                let build = static_build.ok_or_else(|| "material swap produced no build report".to_owned())?;
                let missing_note = if build.missing_textures.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; {} texture(s) missing (not bundled)",
                        build.missing_textures.len()
                    )
                };
                let swapped_shapes: usize = build.swaps.iter().map(|swap| swap.swapped.len()).sum();
                format!(
                    "material swap: installed mod {} '{}' ({} NIF(s), {} shape(s), {} material(s), {} texture(s){}){}",
                    record.id,
                    record.name,
                    build.mesh_paths.len(),
                    swapped_shapes,
                    build.materials.len(),
                    build.textures.len(),
                    missing_note,
                    enabled_note
                )
            };
            Ok((message, true))
        })();
        match result {
            Ok((message, refresh)) => {
                if let Some(dialog) = self.material_dialog.as_mut() {
                    for slot in &mut dialog.slots {
                        slot.replacement = None;
                        slot.replacement_preview = None;
                    }
                    dialog.message = message.clone();
                }
                self.material_preview_revision = self.material_preview_revision.wrapping_add(1).max(1);
                if refresh {
                    self.refresh_mods();
                }
                self.status = message.clone();
                self.mods_status = message;
            }
            Err(error) => {
                if let Some(dialog) = self.material_dialog.as_mut() {
                    dialog.message = error;
                }
            }
        }
    }

    fn open_workbench_armor_prompt(&mut self) {
        if self.material_dialog.is_none() {
            return;
        }
        let value = self
            .material_dialog
            .as_ref()
            .and_then(|dialog| dialog.override_armor.as_ref())
            .map(|spec| {
                let base = spec.source_plugin.display().to_string();
                match (spec.form_id, spec.editor_id.as_deref()) {
                    (Some(id), _) => format!("{base}:0x{id:08X}"),
                    (None, Some(edid)) => format!("{base}:{edid}"),
                    _ => base,
                }
            })
            .unwrap_or_default();
        self.prompt = Some(Prompt {
            title: "Override existing ARMO (workbench skin)".to_owned(),
            hint: "plugin[:0xFormID|editor-id]; blank clears override and creates a new craftable item".to_owned(),
            value,
            action: PromptAction::SetWorkbenchArmor,
            secret: false,
        });
    }

    fn resolve_workbench_armor_spec(raw: &str) -> Result<plugin::ArmorOverrideSpec, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err("empty armor selector".to_owned());
        }
        let (path_text, selector) = match raw.rsplit_once(':') {
            Some((path, selector)) if !path.trim().is_empty() && !selector.trim().is_empty() => {
                (path.trim(), Some(selector.trim()))
            }
            _ => (raw, None),
        };
        let expand_home = |text: &str| -> PathBuf {
            if let Some(rest) = text.strip_prefix("~/")
                && let Ok(home) = std::env::var("HOME")
            {
                return PathBuf::from(home).join(rest);
            }
            PathBuf::from(text)
        };
        let mut plugin_path = expand_home(path_text);
        if !plugin_path.is_file() {
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Ok(Some(install)) = modsmith_core::games::detect_fo4(None) {
                candidates.push(Path::new(&install.data_dir).join(&plugin_path));
            }
            if let Ok(store) = Store::open_default()
                && let Ok(mods) = store.list_mods()
            {
                for record in mods {
                    for file in &record.files {
                        let physical = file.source_path.as_deref().unwrap_or(&file.path);
                        let basename = physical.rsplit('/').next().unwrap_or(physical);
                        if basename.eq_ignore_ascii_case(path_text)
                            || plugin_path
                                .file_name()
                                .and_then(|name| name.to_str())
                                .is_some_and(|wanted| basename.eq_ignore_ascii_case(wanted))
                        {
                            candidates.push(store.mod_content_path(&record.id, physical));
                        }
                    }
                }
            }
            if let Some(found) = candidates.into_iter().find(|candidate| candidate.is_file()) {
                plugin_path = found;
            }
        }
        if !plugin_path.is_file() {
            return Err(format!("existing armor plugin not found: {path_text}"));
        }
        if let Some(selector) = selector {
            let hex_text = selector
                .strip_prefix("0x")
                .or_else(|| selector.strip_prefix("0X"));
            if let Some(hex_text) = hex_text {
                let id = u32::from_str_radix(hex_text, 16)
                    .map_err(|_| format!("invalid ARMO FormID '{selector}'"))?;
                return Ok(plugin::ArmorOverrideSpec {
                    source_plugin: plugin_path,
                    form_id: Some(id),
                    editor_id: None,
                });
            }
            if ((selector.chars().all(|ch| ch.is_ascii_digit()) && selector.len() <= 8)
                || (selector.len() == 8 && selector.chars().all(|ch| ch.is_ascii_hexdigit())))
                && let Ok(id) = u32::from_str_radix(selector, 16)
            {
                return Ok(plugin::ArmorOverrideSpec {
                    source_plugin: plugin_path,
                    form_id: Some(id),
                    editor_id: None,
                });
            }
            return Ok(plugin::ArmorOverrideSpec {
                source_plugin: plugin_path,
                form_id: None,
                editor_id: Some(selector.to_owned()),
            });
        }
        Ok(plugin::ArmorOverrideSpec {
            source_plugin: plugin_path,
            form_id: None,
            editor_id: None,
        })
    }

    fn set_workbench_armor_override(&mut self, raw: &str) {
        let Some(dialog) = self.material_dialog.as_mut() else {
            return;
        };
        if raw.trim().is_empty() {
            dialog.override_armor = None;
            dialog.message = "existing armor override cleared; new craftable item mode".to_owned();
            return;
        }
        match Self::resolve_workbench_armor_spec(raw) {
            Ok(spec) => {
                let name = spec
                    .source_plugin
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("plugin")
                    .to_owned();
                let selector = match (spec.form_id, spec.editor_id.as_deref()) {
                    (Some(id), _) => format!("0x{id:08X}"),
                    (None, Some(edid)) => edid.to_owned(),
                    _ => "single ARMO".to_owned(),
                };
                dialog.override_armor = Some(spec);
                dialog.workbench_mode = true;
                dialog.message = format!(
                    "existing ARMO override: {name} ({selector}); kept source ARMA/first-person models"
                );
            }
            Err(error) => {
                dialog.message = format!("armor override failed: {error}");
            }
        }
    }

    fn handle_material_dialog_click(&mut self, x: f32, y: f32, state: &mut WindowState) {
        let layout = material_dialog_layout(state.width, state.height);
        let in_rect = |rect: (f32, f32, f32, f32)| {
            x >= rect.0 && x <= rect.0 + rect.2 && y >= rect.1 && y <= rect.1 + rect.3
        };
        let mut assign_index: Option<usize> = None;
        let mut apply = false;
        let mut cancel = false;
        {
            let Some(dialog) = self.material_dialog.as_mut() else {
                return;
            };
            if in_rect(layout.filter_rect) {
                dialog.focus = MaterialFocus::Filter;
                return;
            }
            if in_rect(layout.slots_rect) {
                let row = ((y - layout.slots_rect.1) / MATERIAL_ROW_H).floor();
                if row >= 0.0 {
                    let index = dialog.slot_scroll + row as usize;
                    if index < dialog.slots.len() {
                        dialog.selected_slot = index;
                        dialog.focus = MaterialFocus::Slots;
                    }
                }
                return;
            }
            if in_rect(layout.library_rect) {
                let row = ((y - layout.library_rect.1) / MATERIAL_ROW_H).floor();
                if row >= 0.0 {
                    let position = dialog.library_scroll + row as usize;
                    if let Some(&library_index) = dialog.filtered.get(position) {
                        dialog.selected_material = Some(library_index);
                        dialog.focus = MaterialFocus::Library;
                        assign_index = Some(library_index);
                    }
                }
            } else if in_rect(layout.toggle_rect) {
                if dialog.install_profile.is_some() {
                    dialog.enable_in_profile = !dialog.enable_in_profile;
                }
                dialog.focus = MaterialFocus::InstallToggle;
            } else if in_rect(layout.workbench_rect) {
                dialog.workbench_mode = !dialog.workbench_mode;
                dialog.focus = MaterialFocus::WorkbenchToggle;
            } else if in_rect(layout.apply_rect) {
                dialog.focus = MaterialFocus::Apply;
                apply = true;
            } else if in_rect(layout.cancel_rect) {
                dialog.focus = MaterialFocus::Cancel;
                cancel = true;
            }
        }
        if let Some(library_index) = assign_index {
            self.assign_material_to_selected_slot(library_index);
        } else if apply {
            self.apply_material_dialog(state);
        } else if cancel {
            self.clear_material_assignments();
        }
    }

    fn handle_material_dialog_key(&mut self, key: &Key, state: &mut WindowState) {
        let layout = material_dialog_layout(state.width, state.height);
        let mut assign_index: Option<usize> = None;
        let mut apply = false;
        let mut cancel = false;
        let mut open_armor_prompt = false;
        let plain = !self.modifiers.control_key() && !self.modifiers.alt_key();
        if let Some(dialog) = self.material_dialog.as_mut() {
            let next_focus = |focus: MaterialFocus| match focus {
                MaterialFocus::Slots => MaterialFocus::Filter,
                MaterialFocus::Filter => MaterialFocus::Library,
                MaterialFocus::Library => MaterialFocus::InstallToggle,
                MaterialFocus::InstallToggle => MaterialFocus::WorkbenchToggle,
                MaterialFocus::WorkbenchToggle => MaterialFocus::Apply,
                MaterialFocus::Apply => MaterialFocus::Cancel,
                MaterialFocus::Cancel => MaterialFocus::Slots,
            };
            match key {
                Key::Named(NamedKey::Escape) => cancel = true,
                Key::Named(NamedKey::Tab) => dialog.focus = next_focus(dialog.focus),
                Key::Named(NamedKey::Enter) => match dialog.focus {
                    MaterialFocus::Slots | MaterialFocus::Filter => {
                        dialog.focus = MaterialFocus::Library;
                    }
                    MaterialFocus::Library => {
                        if let Some(index) = dialog.selected_material
                            && dialog.filtered.contains(&index)
                        {
                            assign_index = Some(index);
                        }
                    }
                    MaterialFocus::InstallToggle => {
                        if dialog.install_profile.is_some() {
                            dialog.enable_in_profile = !dialog.enable_in_profile;
                        }
                    }
                    MaterialFocus::WorkbenchToggle => {
                        dialog.workbench_mode = !dialog.workbench_mode;
                    }
                    MaterialFocus::Apply => apply = true,
                    MaterialFocus::Cancel => cancel = true,
                },
                Key::Named(NamedKey::ArrowUp) => match dialog.focus {
                    MaterialFocus::Slots => {
                        dialog.selected_slot = dialog.selected_slot.saturating_sub(1);
                        if dialog.selected_slot < dialog.slot_scroll {
                            dialog.slot_scroll = dialog.selected_slot;
                        }
                    }
                    MaterialFocus::Library => {
                        let position = dialog
                            .selected_material
                            .and_then(|index| dialog.filtered.iter().position(|candidate| *candidate == index))
                            .unwrap_or(0);
                        let position = position.saturating_sub(1);
                        dialog.selected_material = dialog.filtered.get(position).copied();
                        if position < dialog.library_scroll {
                            dialog.library_scroll = position;
                        }
                    }
                    MaterialFocus::InstallToggle
                    | MaterialFocus::WorkbenchToggle
                    | MaterialFocus::Apply
                    | MaterialFocus::Cancel => {
                        dialog.focus = next_focus(dialog.focus);
                    }
                    _ => {}
                },
                Key::Named(NamedKey::ArrowDown) => match dialog.focus {
                    MaterialFocus::Slots => {
                        if dialog.selected_slot + 1 < dialog.slots.len() {
                            dialog.selected_slot += 1;
                        }
                        if dialog.selected_slot >= dialog.slot_scroll + layout.slots_rows {
                            dialog.slot_scroll = dialog.selected_slot + 1 - layout.slots_rows;
                        }
                    }
                    MaterialFocus::Library => {
                        let position = dialog
                            .selected_material
                            .and_then(|index| dialog.filtered.iter().position(|candidate| *candidate == index))
                            .unwrap_or(0);
                        let position = (position + 1).min(dialog.filtered.len().saturating_sub(1));
                        dialog.selected_material = dialog.filtered.get(position).copied();
                        if position >= dialog.library_scroll + layout.library_rows {
                            dialog.library_scroll = position + 1 - layout.library_rows;
                        }
                    }
                    MaterialFocus::InstallToggle
                    | MaterialFocus::WorkbenchToggle
                    | MaterialFocus::Apply
                    | MaterialFocus::Cancel => {
                        dialog.focus = next_focus(dialog.focus);
                    }
                    _ => {}
                },
                Key::Named(NamedKey::ArrowLeft) => match dialog.focus {
                    MaterialFocus::Library => dialog.focus = MaterialFocus::Slots,
                    MaterialFocus::InstallToggle | MaterialFocus::WorkbenchToggle => {
                        dialog.focus = next_focus(dialog.focus)
                    }
                    MaterialFocus::Apply | MaterialFocus::Cancel => {
                        dialog.focus = next_focus(dialog.focus);
                    }
                    _ => {}
                },
                Key::Named(NamedKey::ArrowRight) => match dialog.focus {
                    MaterialFocus::Slots => dialog.focus = MaterialFocus::Library,
                    MaterialFocus::InstallToggle | MaterialFocus::WorkbenchToggle => {
                        dialog.focus = next_focus(dialog.focus)
                    }
                    MaterialFocus::Apply | MaterialFocus::Cancel => {
                        dialog.focus = next_focus(dialog.focus);
                    }
                    _ => {}
                },
                Key::Named(NamedKey::Backspace) if dialog.focus == MaterialFocus::Filter => {
                    dialog.filter.pop();
                    refresh_material_filter(dialog);
                    dialog.message.clear();
                }
                Key::Named(NamedKey::Space) if dialog.focus == MaterialFocus::InstallToggle => {
                    if dialog.install_profile.is_some() {
                        dialog.enable_in_profile = !dialog.enable_in_profile;
                    }
                }
                Key::Named(NamedKey::Space) if dialog.focus == MaterialFocus::WorkbenchToggle => {
                    dialog.workbench_mode = !dialog.workbench_mode;
                }
                Key::Character(text) if plain => {
                    if dialog.focus == MaterialFocus::Filter {
                        dialog.filter.push_str(text);
                        refresh_material_filter(dialog);
                        dialog.message.clear();
                    } else if text.eq_ignore_ascii_case("e") {
                        open_armor_prompt = true;
                    } else if dialog.focus == MaterialFocus::InstallToggle && text == " " {
                        if dialog.install_profile.is_some() {
                            dialog.enable_in_profile = !dialog.enable_in_profile;
                        }
                    } else if dialog.focus == MaterialFocus::WorkbenchToggle && text == " " {
                        dialog.workbench_mode = !dialog.workbench_mode;
                    }
                }
                _ => {}
            }
        }
        if let Some(index) = assign_index {
            self.assign_material_to_selected_slot(index);
        } else if apply {
            self.apply_material_dialog(state);
        } else if cancel {
            self.clear_material_assignments();
        } else if open_armor_prompt {
            self.open_workbench_armor_prompt();
        }
    }

    fn profile_context_origin(&self, state_width: f32, state_height: f32) -> Option<(f32, f32)> {
        let context = self.profile_context.as_ref()?;
        let width = 200.0;
        let height = 3.0 * MOD_CONTEXT_ITEM_H + 8.0;
        let x = context.x.clamp(4.0, (state_width - width - 4.0).max(4.0));
        let y = context.y.clamp(4.0, (state_height - height - 4.0).max(4.0));
        Some((x, y))
    }

    fn handle_profile_context_click(&mut self, x: f32, y: f32, state_width: f32, state_height: f32) -> bool {
        let Some(context) = self.profile_context.as_ref() else {
            return false;
        };
        let profile_name = context.profile_name.clone();
        if let Some((mx, my)) = self.profile_context_origin(state_width, state_height) {
            let width = 200.0;
            let height = 3.0 * MOD_CONTEXT_ITEM_H + 8.0;
            if x >= mx && x <= mx + width && y >= my && y <= my + height {
                let row = ((y - my - 4.0) / MOD_CONTEXT_ITEM_H).floor() as isize;
                if row == 1 {
                    self.profile_context = None;
                    self.open_games_dialog();
                } else if row == 2 {
                    self.profile_context = None;
                    self.mods_confirm = Some(ModsConfirm::DeleteProfile(profile_name));
                }
                return true;
            }
        }
        self.profile_context = None;
        true
    }

    fn delete_profile_confirmed(&mut self, profile_name: &str) {
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            if let Some(manifest) = deploy::load_manifest(&store, profile_name).map_err(|e| e.to_string())?
                && !manifest.entries.is_empty()
            {
                return Err(format!(
                    "profile '{profile_name}' is deployed; purge it first"
                ));
            }
            let profile = store.remove_profile(profile_name).map_err(|e| e.to_string())?;
            Ok(format!("deleted profile '{}' ({})", profile.name, profile.game))
        })();
        let previous = self.mods_profile_name();
        self.refresh_mods();
        if previous.as_deref() == Some(profile_name)
            && let Some(name) = self.mods_profile_name()
        {
            self.settings.last_profile = Some(name);
            self.save_settings();
        }
        self.mods_status = match result {
            Ok(message) => message,
            Err(error) => format!("delete profile failed: {error}"),
        };
    }

    fn mod_context_main_origin(&self, state_width: f32, state_height: f32) -> Option<(f32, f32)> {
        let context = self.mod_context.as_ref()?;
        let x = context.x.clamp(4.0, (state_width - MOD_CONTEXT_W - 4.0).max(4.0));
        let height = 10.0 * MOD_CONTEXT_ITEM_H + 8.0;
        let y = context.y.clamp(4.0, (state_height - height - 4.0).max(4.0));
        Some((x, y))
    }

    fn mod_category_menu_entries(&self) -> Vec<String> {
        let mut entries = Vec::new();
        entries.push(loadorder::UNCATEGORIZED.to_owned());
        entries.extend(
            loadorder::DEFAULT_CATEGORIES
                .iter()
                .map(|category| (*category).to_owned()),
        );
        for custom in &self.custom_categories {
            if !entries
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(custom))
            {
                entries.push(custom.clone());
            }
        }
        entries.push(NEW_MOD_CATEGORY_ENTRY.to_owned());
        entries
    }

    fn mod_context_sub_origin(&self, state_width: f32, state_height: f32) -> Option<(f32, f32)> {
        let (mx, my) = self.mod_context_main_origin(state_width, state_height)?;
        let x = if mx + MOD_CONTEXT_W + MOD_CATEGORY_SUB_W + 2.0 <= state_width {
            mx + MOD_CONTEXT_W
        } else {
            (mx - MOD_CATEGORY_SUB_W).max(4.0)
        };
        let height = self.mod_category_menu_entries().len() as f32 * MOD_CONTEXT_ITEM_H + 8.0;
        let y = my.clamp(4.0, (state_height - height - 4.0).max(4.0));
        Some((x, y))
    }

    fn create_custom_category_from_prompt(&mut self, name: &str) {
        let name = name.trim();
        let mod_id = self.new_category_for_mod.take();
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|error| error.to_string())?;
            let categories = store
                .add_custom_category(name)
                .map_err(|error| error.to_string())?;
            let stored = categories
                .iter()
                .find(|category| category.eq_ignore_ascii_case(name))
                .cloned()
                .unwrap_or_else(|| name.to_owned());
            let mut message = format!("custom category '{stored}' added");
            if let Some(mod_id) = &mod_id {
                store
                    .set_category(mod_id, Some(&stored))
                    .map_err(|error| error.to_string())?;
                message.push_str(&format!("; {mod_id} assigned to it"));
            }
            Ok(message)
        })();
        self.refresh_mods();
        self.mods_status = match result {
            Ok(message) => message,
            Err(error) => format!("add category failed: {error}"),
        };
    }

    fn rename_mod_from_prompt(&mut self, name: &str) {
        let Some(mod_id) = self.rename_mod_for.take() else {
            return;
        };
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|error| error.to_string())?;
            let record = store
                .rename_mod(&mod_id, name)
                .map_err(|error| error.to_string())?;
            Ok(format!("renamed mod {} to '{}'", record.id, record.name))
        })();
        self.refresh_mods();
        self.mods_status = match result {
            Ok(message) => message,
            Err(error) => format!("rename mod failed: {error}"),
        };
    }

    fn set_mod_category_from_menu(&mut self, mod_id: &str, category: Option<&str>) {
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            store.set_category(mod_id, category).map_err(|e| e.to_string())?;
            Ok(format!(
                "category for {mod_id}: {}",
                category.unwrap_or("UNCATEGORIZED")
            ))
        })();
        self.refresh_mods();
        self.mods_status = match result {
            Ok(message) => message,
            Err(error) => format!("set category failed: {error}"),
        };
    }

    fn handle_mod_context_click(&mut self, x: f32, y: f32, state_width: f32, state_height: f32) -> bool {
        let Some(context) = self.mod_context.as_ref() else {
            return false;
        };
        let mod_id = context.mod_id.clone();
        let submenu = context.category_submenu;
        if let Some((mx, my)) = self.mod_context_main_origin(state_width, state_height) {
            let height = 10.0 * MOD_CONTEXT_ITEM_H + 8.0;
            if x >= mx && x <= mx + MOD_CONTEXT_W && y >= my && y <= my + height {
                let row = ((y - my - 4.0) / MOD_CONTEXT_ITEM_H).floor() as isize;
                match row {
                    1 => {
                        self.mod_context = None;
                        let current = self
                            .mods
                            .iter()
                            .find(|record| record.id == mod_id)
                            .map(|record| record.name.clone())
                            .unwrap_or_default();
                        self.rename_mod_for = Some(mod_id);
                        self.prompt = Some(Prompt {
                            title: "Rename mod".to_owned(),
                            hint: "Display title in the mod list; Enter saves the new name"
                                .to_owned(),
                            value: current,
                            action: PromptAction::RenameMod,
                            secret: false,
                        });
                        self.mods_status =
                            "rename mod: type a recognizable title and press Enter".to_owned();
                    }
                    2 => {
                        self.mod_context = None;
                        self.toggle_mod(&mod_id);
                    }
                    3 => {
                        if let Some(context) = &mut self.mod_context {
                            context.category_submenu = true;
                        }
                    }
                    4 => {
                        self.mod_context = None;
                        self.move_mod_in_display_order(&mod_id, -1);
                    }
                    5 => {
                        self.mod_context = None;
                        self.move_mod_in_display_order(&mod_id, 1);
                    }
                    6 => {
                        self.mod_context = None;
                        self.open_fomod_dialog(&mod_id);
                    }
                    7 => {
                        self.mod_context = None;
                        self.check_mod_update(&mod_id);
                    }
                    8 => {
                        self.mod_context = None;
                        self.open_mod_nexus_page(&mod_id);
                    }
                    9 => {
                        self.mod_context = None;
                        self.mods_confirm = Some(ModsConfirm::RemoveMod(mod_id));
                    }
                    _ => {}
                }
                return true;
            }
        }
        if submenu
            && let Some((sx, sy)) = self.mod_context_sub_origin(state_width, state_height)
        {
            let entries = self.mod_category_menu_entries();
            let height = entries.len() as f32 * MOD_CONTEXT_ITEM_H + 8.0;
            if x >= sx && x <= sx + MOD_CATEGORY_SUB_W && y >= sy && y <= sy + height {
                let row = ((y - sy - 4.0) / MOD_CONTEXT_ITEM_H).floor() as usize;
                if row < entries.len() {
                    let entry = entries[row].clone();
                    self.mod_context = None;
                    if row + 1 == entries.len() {
                        self.new_category_for_mod = Some(mod_id);
                        self.prompt = Some(Prompt {
                            title: "New category".to_owned(),
                            hint: "Name for a custom category; Enter creates it and assigns the selected mod"
                                .to_owned(),
                            value: String::new(),
                            action: PromptAction::NewCategory,
                            secret: false,
                        });
                        self.mods_status =
                            "new custom category: type a name and press Enter".to_owned();
                    } else if row == 0 {
                        self.set_mod_category_from_menu(&mod_id, None);
                    } else {
                        self.set_mod_category_from_menu(&mod_id, Some(&entry));
                    }
                }
                return true;
            }
        }
        self.mod_context = None;
        true
    }

    fn profile_play_rect(&self, row_y: f32) -> (f32, f32, f32, f32) {
        let button_width = 54.0f32;
        let button_height = (self.profile_row_height() - 8.0).max(16.0);
        (MODS_PANEL_WIDTH - button_width - 10.0, row_y + 4.0, button_width, button_height)
    }

    fn poll_play_result(&mut self) {
        let result = self
            .play_result
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(result) = result {
            self.play_in_progress = None;
            self.refresh_mods();
            self.mods_status = match result {
                Ok(message) => message,
                Err(error) => format!("Play failed: {error}"),
            };
        }
    }

    fn open_nexus_dialog(&mut self) {
        self.workspace = Workspace::Mods;
        self.menu_open = false;
        let message = if self.nexus_key_set {
            "paste an nxm:// link or a Nexus mod page URL and press Enter/Fetch".to_owned()
        } else {
            "Nexus API key not set (File > Settings > Nexus API key); nxm/download will fail until set"
                .to_owned()
        };
        self.nexus_dialog = Some(NexusDownloadDialog {
            input: String::new(),
            files: Vec::new(),
            selected: 0,
            scroll: 0,
            message,
        });
        self.mods_status =
            "Nexus download: nxm:// link or mod page URL; Fetch lists files; Enter downloads"
                .to_owned();
    }

    fn poll_nexus_result(&mut self) {
        let result = self
            .nexus_result
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let Some(result) = result else {
            return;
        };
        self.nexus_busy = false;
        match result {
            Ok(NexusUiResult::Files(files)) => {
                let count = files.len();
                let message = if count == 0 {
                    "Nexus returned no files for this mod".to_owned()
                } else {
                    format!("{count} file(s) fetched; select a file and press Download")
                };
                if let Some(dialog) = self.nexus_dialog.as_mut() {
                    dialog.files = files;
                    dialog.selected = 0;
                    dialog.scroll = 0;
                    dialog.message = message.clone();
                }
                self.mods_status = message;
            }
            Ok(NexusUiResult::Installed(message)) => {
                self.refresh_mods();
                self.nexus_dialog = None;
                self.mods_status = message;
            }
            Err(error) => {
                let message = format!("Nexus action failed: {error}");
                if let Some(dialog) = self.nexus_dialog.as_mut() {
                    dialog.message = message.clone();
                }
                self.mods_status = message;
            }
        }
    }

    fn poll_mod_update_result(&mut self) {
        let result = self
            .mod_update_result
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(result) = result {
            self.mod_update_busy = false;
            self.mods_status = match result {
                Ok(message) => message,
                Err(error) => format!("Nexus update check failed: {error}"),
            };
        }
    }

    fn check_mod_update(&mut self, mod_id: &str) {
        let Some(record) = self
            .mods
            .iter()
            .find(|record| record.id == mod_id)
            .cloned()
        else {
            self.mods_status = format!("mod '{mod_id}' not found");
            return;
        };
        let Some(nexus_ref) = record.nexus.clone() else {
            self.mods_status =
                format!("'{}' has no Nexus ID; cannot check for updates", record.name);
            return;
        };
        if self.mod_update_busy {
            self.mods_status = "Nexus update check already running...".to_owned();
            return;
        }
        if nexus::read_api_key().is_err() {
            self.mods_status =
                "Nexus API key not set (File > Settings > Nexus API key); cannot check updates"
                    .to_owned();
            return;
        }
        self.mod_update_busy = true;
        self.mods_status = format!("checking Nexus update for '{}'...", record.name);
        let slot = self.mod_update_result.clone();
        let display_name = record.name.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<String, String> {
                let client = NexusClient::from_config().map_err(|error| error.to_string())?;
                let status = client
                    .mod_update_status(&nexus_ref.game, nexus_ref.mod_id, nexus_ref.file_id)
                    .map_err(|error| error.to_string())?;
                if status.update_available {
                    let latest_id = status
                        .latest_file_id
                        .map(|id| id.to_string())
                        .unwrap_or_else(|| "?".to_owned());
                    let latest_name = status
                        .latest_file_name
                        .clone()
                        .unwrap_or_else(|| "?".to_owned());
                    let version = status
                        .latest_version
                        .as_deref()
                        .map(|version| format!(" v{version}"))
                        .unwrap_or_default();
                    let mut message = format!(
                        "Nexus update available for '{}': {}{} [file {}]",
                        display_name, latest_name, version, latest_id
                    );
                    if let Some(installed) = status.installed_file_name.as_deref() {
                        message.push_str(&format!("; installed: {installed}"));
                    }
                    Ok(message)
                } else {
                    let latest_id = status
                        .latest_file_id
                        .unwrap_or(status.installed_file_id);
                    let version = status
                        .latest_version
                        .as_deref()
                        .map(|version| format!(" v{version}"))
                        .unwrap_or_default();
                    Ok(format!(
                        "'{}' is up to date with Nexus (file {}{})",
                        display_name, latest_id, version
                    ))
                }
            })();
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(result);
            }
        });
    }

    fn open_mod_nexus_page(&mut self, mod_id: &str) {
        let Some(record) = self.mods.iter().find(|record| record.id == mod_id) else {
            self.mods_status = format!("mod '{mod_id}' not found");
            return;
        };
        let Some(nexus_ref) = record.nexus.as_ref() else {
            self.mods_status =
                format!("'{}' has no Nexus ID; cannot open the Nexus page", record.name);
            return;
        };
        let Some(url) = nexus::mod_page_url(&nexus_ref.game, nexus_ref.mod_id) else {
            self.mods_status = format!(
                "'{}' has an unsupported Nexus game '{}'",
                record.name, nexus_ref.game
            );
            return;
        };
        match std::process::Command::new("xdg-open")
            .arg(&url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(_) => {
                self.mods_status = format!("opened Nexus page for '{}': {}", record.name, url);
            }
            Err(error) => {
                self.mods_status = format!("could not open browser for {url}: {error}");
            }
        }
    }

    fn records_plugin_visible(&self, height: f32) -> usize {
        ((height - RECORDS_PLUGIN_TOP - 30.0) / RECORDS_PLUGIN_ROW_H)
            .floor()
            .max(1.0) as usize
    }

    fn records_conflict_visible(&self, height: f32) -> usize {
        ((height - RECORDS_LIST_TOP - 28.0) / RECORDS_ROW_H)
            .floor()
            .max(1.0) as usize
    }

    fn start_records_index(&mut self) {
        if self.records_busy {
            return;
        }
        let Some(profile_name) = self.mods_profile_name() else {
            self.records_status = "no profile selected".to_owned();
            return;
        };
        self.records_busy = true;
        self.records_error = None;
        self.records_status = "Indexing active plugins...".to_owned();
        self.records_index = None;
        self.records_filtered.clear();
        self.records_selected = 0;
        self.records_scroll = 0;
        self.records_plugin_scroll = 0;
        self.records_plugin_filter = None;
        self.records_detail = None;
        self.records_detail_scroll = 0;
        self.records_browse = None;
        self.records_browse_filtered.clear();
        self.records_batch_confirm = None;
        if let Ok(mut progress) = self.records_progress.lock() {
            *progress = "Indexing plugins...".to_owned();
        }
        if let Ok(mut result) = self.records_result.lock() {
            *result = None;
        }
        let progress = self.records_progress.clone();
        let slot = self.records_result.clone();
        let loot_sort = self.settings.loot_sort;
        std::thread::spawn(move || {
            let result = (|| -> Result<records::RecordsIndex, String> {
                let store = Store::open_default().map_err(|error| error.to_string())?;
                records::index_profile_plugins(
                    &store,
                    &profile_name,
                    None,
                    None,
                    &core_plugins::PluginsSyncOptions {
                        loot: loot_sort,
                        loot_masterlist: None,
                        loot_userlist: None,
                    },
                    |message| {
                        if let Ok(mut progress) = progress.lock() {
                            *progress = message.to_owned();
                        }
                    },
                )
                .map_err(|error| error.to_string())
            })();
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(result);
            }
        });
    }

    fn poll_records_result(&mut self) {
        let result = self
            .records_result
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let Some(result) = result else {
            return;
        };
        self.records_busy = false;
        match result {
            Ok(index) => {
                self.records_status = format!(
                    "{} active plugins, {} records scanned, {} conflicts",
                    index.plugins.len(),
                    index.scanned_records,
                    index.conflicts.len()
                );
                self.records_error = None;
                self.records_index = Some(index);
                self.records_browse = None;
                self.records_browse_filtered.clear();
                self.records_plugin_filter = None;
                self.refresh_records_filter();
            }
            Err(error) => {
                self.records_error = Some(error.clone());
                self.records_status = format!("Records index failed: {error}");
            }
        }
    }

    fn records_list_len(&self) -> usize {
        if self.records_browse.is_some() {
            self.records_browse_filtered.len()
        } else {
            self.records_filtered.len()
        }
    }

    fn refresh_records_filter(&mut self) {
        self.records_batch_confirm = None;
        if self.records_browse.is_some() {
            let needle = self.records_search.trim().to_ascii_lowercase();
            let mut filtered = Vec::new();
            if let Some(browse) = &self.records_browse {
                for (record_index, record) in browse.records.iter().enumerate() {
                    if needle.is_empty()
                        || record.signature.to_ascii_lowercase().contains(&needle)
                        || record
                            .editor_id
                            .as_deref()
                            .is_some_and(|value| value.to_ascii_lowercase().contains(&needle))
                        || record
                            .full_name
                            .as_deref()
                            .is_some_and(|value| value.to_ascii_lowercase().contains(&needle))
                        || format!("{:08X}", record.raw_form_id)
                            .to_ascii_lowercase()
                            .contains(&needle)
                        || format!("{:06X}", record.raw_form_id & 0x00FF_FFFF)
                            .to_ascii_lowercase()
                            .contains(&needle)
                        || browse.plugin_name.to_ascii_lowercase().contains(&needle)
                    {
                        filtered.push(record_index);
                    }
                }
            }
            self.records_browse_filtered = filtered;
            self.records_selected = 0;
            self.records_provider_selected = usize::MAX;
            self.records_scroll = 0;
            self.records_detail_scroll = 0;
            self.load_records_detail();
            return;
        }
        let Some(index) = &self.records_index else {
            self.records_filtered.clear();
            self.records_detail = None;
            return;
        };
        let needle = self.records_search.trim().to_ascii_lowercase();
        let plugin_filter = self.records_plugin_filter;
        let mut filtered = Vec::new();
        for (conflict_index, conflict) in index.conflicts.iter().enumerate() {
            let plugin_match = plugin_filter.is_none_or(|order| {
                conflict
                    .providers
                    .iter()
                    .any(|provider| provider.plugin_order == order)
            });
            if !plugin_match {
                continue;
            }
            if !needle.is_empty() {
                let matches = conflict.key.to_ascii_lowercase().contains(&needle)
                    || conflict.signature.to_ascii_lowercase().contains(&needle)
                    || conflict
                        .editor_id
                        .as_deref()
                        .is_some_and(|value| value.to_ascii_lowercase().contains(&needle))
                    || conflict
                        .full_name
                        .as_deref()
                        .is_some_and(|value| value.to_ascii_lowercase().contains(&needle))
                    || conflict.providers.iter().any(|provider| {
                        provider.plugin_name.to_ascii_lowercase().contains(&needle)
                    });
                if !matches {
                    continue;
                }
            }
            filtered.push(conflict_index);
        }
        self.records_filtered = filtered;
        self.records_selected = 0;
        self.records_provider_selected = usize::MAX;
        self.records_scroll = 0;
        self.records_detail_scroll = 0;
        self.load_records_detail();
    }

    fn select_records_provider(&mut self, row: usize) {
        self.records_batch_confirm = None;
        if self.records_browse.is_some() {
            return;
        }
        let Some(index) = &self.records_index else {
            return;
        };
        let Some(&conflict_index) = self.records_filtered.get(self.records_selected) else {
            return;
        };
        let Some(conflict) = index.conflicts.get(conflict_index) else {
            return;
        };
        if row < conflict.providers.len() {
            self.records_provider_selected = row;
            self.records_detail_scroll = 0;
            self.load_records_detail();
        }
    }

    fn load_records_detail(&mut self) {
        if let Some(browse) = &self.records_browse {
            let summary = self
                .records_browse_filtered
                .get(self.records_selected)
                .and_then(|&record_index| browse.records.get(record_index))
                .cloned();
            let Some(summary) = summary else {
                self.records_detail = None;
                return;
            };
            let Some(index) = &self.records_index else {
                self.records_detail = None;
                return;
            };
            let Some(plugin) = index
                .plugins
                .iter()
                .find(|plugin| plugin.order == browse.plugin_order)
                .cloned()
            else {
                self.records_detail = None;
                return;
            };
            let cache_key = format!("browse:{}:{}", plugin.order, summary.offset);
            if self
                .records_detail
                .as_ref()
                .is_some_and(|(key, _)| key == &cache_key)
            {
                return;
            }
            match records::read_record_detail(Path::new(&plugin.path), summary.offset) {
                Ok(detail) => self.records_detail = Some((cache_key, detail)),
                Err(error) => {
                    self.records_detail = Some((
                        cache_key,
                        records::RecordDetail {
                            signature: summary.signature.clone(),
                            raw_form_id: summary.raw_form_id,
                            flags: summary.flags,
                            compressed: summary.compressed,
                            fields: vec![records::RecordFieldDetail {
                                signature: "ERR".to_owned(),
                                size: 0,
                                preview: format!("could not read record: {error}"),
                            }],
                        },
                    ));
                }
            }
            return;
        }
        let Some(index) = &self.records_index else {
            self.records_detail = None;
            return;
        };
        let Some(&conflict_index) = self.records_filtered.get(self.records_selected) else {
            self.records_detail = None;
            return;
        };
        let Some(conflict) = index.conflicts.get(conflict_index) else {
            self.records_detail = None;
            return;
        };
        if conflict.providers.is_empty() {
            self.records_detail = None;
            return;
        }
        let provider_index = self
            .records_provider_selected
            .min(conflict.providers.len() - 1);
        self.records_provider_selected = provider_index;
        let Some(provider) = conflict.providers.get(provider_index) else {
            self.records_detail = None;
            return;
        };
        let cache_key = format!(
            "{}:{}:{}:{}",
            conflict.key, provider_index, provider.plugin_order, provider.offset
        );
        if self
            .records_detail
            .as_ref()
            .is_some_and(|(key, _)| key == &cache_key)
        {
            return;
        }
        let Some(plugin) = index
            .plugins
            .iter()
            .find(|plugin| plugin.order == provider.plugin_order)
        else {
            self.records_detail = None;
            return;
        };
        match records::read_record_detail(Path::new(&plugin.path), provider.offset) {
            Ok(detail) => self.records_detail = Some((cache_key, detail)),
            Err(error) => {
                self.records_detail = Some((
                    cache_key,
                    records::RecordDetail {
                        signature: conflict.signature.clone(),
                        raw_form_id: provider.raw_form_id,
                        flags: provider.flags,
                        compressed: provider.compressed,
                        fields: vec![records::RecordFieldDetail {
                            signature: "ERR".to_owned(),
                            size: 0,
                            preview: format!("could not read record: {error}"),
                        }],
                    },
                ));
            }
        }
    }

    fn select_records_row(&mut self, row: usize, height: f32) {
        self.records_batch_confirm = None;
        let len = self.records_list_len();
        if row >= len {
            return;
        }
        self.records_selected = row;
        self.records_provider_selected = usize::MAX;
        self.records_detail_scroll = 0;
        let visible = self.records_conflict_visible(height);
        if self.records_selected < self.records_scroll {
            self.records_scroll = self.records_selected;
        } else if self.records_selected >= self.records_scroll + visible {
            self.records_scroll = self.records_selected + 1 - visible;
        }
        let max_scroll = len.saturating_sub(visible);
        self.records_scroll = self.records_scroll.min(max_scroll);
        self.load_records_detail();
    }

    fn start_plugin_browse(&mut self, order: usize) {
        self.records_batch_confirm = None;
        let Some(plugin) = self
            .records_index
            .as_ref()
            .and_then(|index| index.plugins.iter().find(|plugin| plugin.order == order))
            .cloned()
        else {
            self.records_status = "select a plugin first".to_owned();
            return;
        };
        if plugin.base_game {
            self.records_status = format!(
                "record browser refuses official base plugin '{}' (select a mod plugin)",
                plugin.name
            );
            return;
        }
        match records::list_plugin_records(Path::new(&plugin.path)) {
            Ok(records_list) => {
                self.records_browse = Some(PluginBrowseState {
                    plugin_order: plugin.order,
                    plugin_name: plugin.name.clone(),
                    records: records_list,
                });
                self.records_plugin_filter = Some(plugin.order);
                self.records_search.clear();
                self.records_search_active = false;
                self.records_selected = 0;
                self.records_scroll = 0;
                self.records_detail_scroll = 0;
                self.records_detail = None;
                self.refresh_records_filter();
                self.records_status = "all plugin records loaded".to_owned();
            }
            Err(error) => {
                self.records_status = format!(
                    "could not browse records of '{}': {error}",
                    plugin.name
                );
            }
        }
    }

    fn close_plugin_browse(&mut self) {
        self.records_browse = None;
        self.records_browse_filtered.clear();
        self.records_search.clear();
        self.records_search_active = false;
        self.records_selected = 0;
        self.records_scroll = 0;
        self.records_detail_scroll = 0;
        self.records_detail = None;
        self.refresh_records_filter();
        let plugin_name = self
            .records_plugin_filter
            .and_then(|order| {
                self.records_index
                    .as_ref()
                    .and_then(|index| index.plugins.iter().find(|plugin| plugin.order == order))
            })
            .map(|plugin| plugin.name.clone());
        if let Some(plugin_name) = plugin_name {
            self.records_status = format!(
                "conflict view filtered to '{}'; press B for all records of this mod plugin",
                plugin_name
            );
        }
    }

    fn set_records_plugin_filter(&mut self, order: Option<usize>) {
        self.records_browse = None;
        self.records_browse_filtered.clear();
        self.records_plugin_filter = order;
        self.records_detail = None;
        self.refresh_records_filter();
        self.records_search_active = false;
    }

    fn handle_records_click(&mut self, x: f32, y: f32, state: &WindowState) {
        let width = state.width;
        let height = state.height;
        let (sx, sy, sw, sh) = records_search_rect(width);
        if x >= sx && x <= sx + sw && y >= sy && y <= sy + sh {
            self.records_search_active = true;
            return;
        }
        let (rx, ry, rw, rh) = records_refresh_rect(width);
        if x >= rx && x <= rx + rw && y >= ry && y <= ry + rh {
            self.start_records_index();
            return;
        }
        self.records_search_active = false;
        if self.records_busy {
            return;
        }
        let Some(index) = &self.records_index else {
            return;
        };
        if x < RECORDS_PLUGIN_W && y >= RECORDS_PLUGIN_TOP {
            let row = ((y - RECORDS_PLUGIN_TOP) / RECORDS_PLUGIN_ROW_H).floor() as usize;
            let plugin_index = self.records_plugin_scroll + row;
            if let Some(plugin) = index.plugins.get(plugin_index) {
                let order = plugin.order;
                let next = if self.records_plugin_filter == Some(order) {
                    None
                } else {
                    Some(order)
                };
                self.set_records_plugin_filter(next);
            }
            return;
        }
        let list_x = RECORDS_PLUGIN_W + 12.0;
        let list_w = records_list_width(width);
        let detail_x = list_x + list_w + 10.0;
        let detail_w = (width - detail_x - 12.0).max(160.0);
        let override_button = (
            detail_x + (detail_w - 152.0).max(0.0),
            RECORDS_LIST_HEADER_Y - 2.0,
            152.0,
            20.0,
        );
        if x >= override_button.0
            && x <= override_button.0 + override_button.2
            && y >= override_button.1
            && y <= override_button.1 + override_button.3
            && self.records_list_len() > 0
        {
            self.open_override_dialog();
            return;
        }
        if x >= list_x && x <= list_x + list_w && y >= RECORDS_LIST_TOP {
            let row = ((y - RECORDS_LIST_TOP) / RECORDS_ROW_H).floor() as usize;
            let position = self.records_scroll + row;
            self.select_records_row(position, height);
            return;
        }
        if x >= detail_x && y >= RECORDS_LIST_TOP + 18.0 {
            let provider_row = ((y - (RECORDS_LIST_TOP + 18.0)) / 18.0).floor() as usize;
            self.select_records_provider(provider_row);
        }
    }

    fn handle_records_wheel(&mut self, dy: f32, width: f32, height: f32, x: f32, y: f32) {
        if self.records_busy {
            return;
        }
        let Some(index) = &self.records_index else {
            return;
        };
        if x < RECORDS_PLUGIN_W && y >= RECORDS_PLUGIN_TOP {
            let visible = self.records_plugin_visible(height);
            let max_scroll = index.plugins.len().saturating_sub(visible);
            let step = 3;
            if dy < 0.0 {
                self.records_plugin_scroll = (self.records_plugin_scroll + step).min(max_scroll);
            } else if dy > 0.0 {
                self.records_plugin_scroll = self.records_plugin_scroll.saturating_sub(step);
            }
            return;
        }
        let list_x = RECORDS_PLUGIN_W + 12.0;
        let list_w = records_list_width(width);
        if x >= list_x && x <= list_x + list_w && y >= RECORDS_LIST_TOP {
            let visible = self.records_conflict_visible(height);
            let max_scroll = self.records_list_len().saturating_sub(visible);
            if dy < 0.0 {
                self.records_scroll = (self.records_scroll + 3).min(max_scroll);
            } else if dy > 0.0 {
                self.records_scroll = self.records_scroll.saturating_sub(3);
            }
            return;
        }
        if x > list_x + list_w && y >= RECORDS_LIST_TOP {
            if dy < 0.0 {
                self.records_detail_scroll = self.records_detail_scroll.saturating_add(3);
            } else if dy > 0.0 {
                self.records_detail_scroll = self.records_detail_scroll.saturating_sub(3);
            }
        }
    }

    fn handle_records_key(&mut self, key: &Key, state_height: f32) {
        if self.menu_open {
            if matches!(key, Key::Named(NamedKey::Escape)) {
                self.menu_open = false;
            }
            return;
        }
        let ctrl = self.modifiers.control_key();
        let alt = self.modifiers.alt_key();
        if ctrl {
            match key {
                Key::Character(text) if text.eq_ignore_ascii_case("q") => self.request_quit(),
                Key::Character(text) if text.eq_ignore_ascii_case("n") => {
                    self.prompt = Some(Prompt {
                        title: "New empty base plugin".to_owned(),
                        hint: "Creates an empty .esp/.esl as a PATCHES mod enabled last; overrides (O) append to it".to_owned(),
                        value: "NewBase.esp".to_owned(),
                        action: PromptAction::NewRecordsBase,
                        secret: false,
                    });
                }
                Key::Character(text) if text.eq_ignore_ascii_case("f") => {
                    self.records_search_active = true;
                }
                Key::Character(text) if text.eq_ignore_ascii_case("r") => {
                    self.start_records_index();
                }
                Key::Character(text) if text == "1" => {
                    self.workspace = Workspace::Mods;
                    if !self.mods_loaded {
                        self.refresh_mods();
                    }
                }
                Key::Character(text) if text == "2" && self.studio_tools_available() => {
                    self.workspace = Workspace::Studio;
                }
                Key::Character(text) if text == "3" && self.studio_tools_available() => {
                    self.workspace = Workspace::Materials;
                    if self.material_dialog.is_none() {
                        self.open_material_swap_dialog();
                    }
                }
                _ => {}
            }
            return;
        }
        let batch_key = matches!(
            key,
            Key::Character(text)
                if text.eq_ignore_ascii_case("p") && !alt && !self.records_search_active
        );
        if !batch_key {
            self.records_batch_confirm = None;
        }
        match key {
            Key::Named(NamedKey::F5) => {
                self.start_records_index();
            }
            Key::Named(NamedKey::Escape) => {
                if self.records_search_active {
                    self.records_search_active = false;
                    self.records_search.clear();
                    self.refresh_records_filter();
                } else if self.records_browse.is_some() {
                    self.close_plugin_browse();
                } else if self.records_plugin_filter.is_some() {
                    self.set_records_plugin_filter(None);
                } else {
                    self.workspace = Workspace::Mods;
                }
            }
            Key::Named(NamedKey::ArrowUp) => {
                if self.records_selected > 0 {
                    self.select_records_row(self.records_selected - 1, state_height);
                }
            }
            Key::Named(NamedKey::ArrowDown) => {
                if self.records_selected + 1 < self.records_list_len() {
                    self.select_records_row(self.records_selected + 1, state_height);
                }
            }
            Key::Named(NamedKey::PageUp) => {
                let visible = self.records_conflict_visible(state_height);
                let next = self.records_selected.saturating_sub(visible);
                self.select_records_row(next, state_height);
            }
            Key::Named(NamedKey::PageDown) => {
                let visible = self.records_conflict_visible(state_height);
                let len = self.records_list_len();
                if len > 0 {
                    let next = (self.records_selected + visible).min(len - 1);
                    self.select_records_row(next, state_height);
                }
            }
            Key::Named(NamedKey::Home) => self.select_records_row(0, state_height),
            Key::Named(NamedKey::End) => {
                let len = self.records_list_len();
                if len > 0 {
                    self.select_records_row(len - 1, state_height);
                }
            }
            Key::Named(NamedKey::Backspace) if self.records_search_active => {
                self.records_search.pop();
                self.refresh_records_filter();
            }
            Key::Named(NamedKey::Enter) if self.records_search_active => {
                self.records_search_active = false;
            }
            Key::Character(text) if self.records_search_active && !alt => {
                self.records_search.push_str(text);
                self.refresh_records_filter();
            }
            Key::Character(text) if !self.records_search_active && !alt && text.eq_ignore_ascii_case("c") => {
                self.clean_selected_plugin_itm();
            }
            Key::Character(text) if !self.records_search_active && !alt && text.eq_ignore_ascii_case("p") => {
                self.handle_batch_append_key();
            }
            Key::Character(text) if !self.records_search_active && !alt && text.eq_ignore_ascii_case("o") => {
                self.open_override_dialog();
            }
            Key::Character(text) if !self.records_search_active && !alt && text.eq_ignore_ascii_case("b") => {
                if self.records_browse.is_some() {
                    self.close_plugin_browse();
                } else if let Some(order) = self.records_plugin_filter {
                    self.start_plugin_browse(order);
                } else {
                    self.records_status =
                        "click a mod plugin in the sidebar first, then press B to browse all its records"
                            .to_owned();
                }
            }
            Key::Character(text) if !self.records_search_active && !alt && text == "[" => {
                if self.records_browse.is_none() {
                    let next = self.records_provider_selected.saturating_sub(1);
                    self.select_records_provider(next);
                }
            }
            Key::Character(text) if !self.records_search_active && !alt && text == "]" => {
                if self.records_browse.is_none() {
                    let next = self.records_provider_selected.saturating_add(1);
                    self.select_records_provider(next);
                }
            }
            Key::Character(text) if text == "/" && !alt => {
                self.records_search_active = true;
            }
            _ => {}
        }
    }

    fn build_records_workspace_ui(
        &self,
        ui: &mut UiBuilder,
        state: &WindowState,
        screen: (f32, f32),
    ) {
        ui.rect(0.0, 0.0, state.width, state.height, [0.05, 0.06, 0.08], screen);
        self.draw_topbar(ui, state, screen, "", "");
        let width = state.width;
        let height = state.height;
        ui.text("Records & Conflicts", WORKSPACE_TITLE_X, 6.0, 1.15, [0.90, 0.94, 0.98], screen);
        // Readability floor: never render Records workspace text below 12 px
        // (BodySlide/plugin data is dense; scales below ~0.82 at 1.0 become <10 px).
        ui.font_scale = 1.22;
        let progress_state = self
            .records_progress
            .lock()
            .map(|progress| progress.clone())
            .unwrap_or_default();
        ui.rect(0.0, MENU_HEIGHT + 1.0, RECORDS_PLUGIN_W - 2.0, height - MENU_HEIGHT, [0.065, 0.075, 0.10], screen);
        ui.rect(RECORDS_PLUGIN_W - 2.0, MENU_HEIGHT + 1.0, 2.0, height - MENU_HEIGHT, [0.20, 0.24, 0.30], screen);
        ui.text("PLUGINS  (load order)", 12.0, 40.0, 1.05, [0.78, 0.86, 0.93], screen);
        ui.text("click = filter conflicts | B = all records", 12.0, 55.0, 0.82, [0.52, 0.60, 0.68], screen);
        let plugin_visible = self.records_plugin_visible(height);
        if let Some(index) = &self.records_index {
            let max_scroll = index.plugins.len().saturating_sub(plugin_visible);
            let start = self.records_plugin_scroll.min(max_scroll);
            for row in 0..plugin_visible {
                let plugin_index = start + row;
                let Some(plugin) = index.plugins.get(plugin_index) else {
                    break;
                };
                let row_y = RECORDS_PLUGIN_TOP + row as f32 * RECORDS_PLUGIN_ROW_H;
                let active = self.records_plugin_filter == Some(plugin.order);
                if active {
                    ui.rect(4.0, row_y - 1.0, RECORDS_PLUGIN_W - 10.0, RECORDS_PLUGIN_ROW_H - 1.0, [0.16, 0.25, 0.34], screen);
                }
                let marker = if plugin.base_game {
                    "base"
                } else if plugin.is_light {
                    "esl"
                } else {
                    "mod"
                };
                let label = format!(
                    "#{:03} {} [{}] {}{}{}{}",
                    plugin.order + 1,
                    plugin.name,
                    marker,
                    plugin.record_count,
                    if plugin.itm_count > 0 {
                        format!(" itm:{}", plugin.itm_count)
                    } else {
                        String::new()
                    },
                    if plugin.udr_count > 0 {
                        format!(" udr:{}", plugin.udr_count)
                    } else {
                        String::new()
                    },
                    if active { " *" } else { "" }
                );
                let label = ui.fit_text(&label, RECORDS_PLUGIN_W - 16.0, 0.82);
                ui.text(
                    &label,
                    8.0,
                    row_y + 2.0,
                    0.82,
                    if active {
                        [1.0, 0.94, 0.72]
                    } else if plugin.base_game {
                        [0.70, 0.78, 0.86]
                    } else {
                        [0.84, 0.88, 0.92]
                    },
                    screen,
                );
            }
        }
        let (sx, sy, sw, sh) = records_search_rect(width);
        ui.rect(sx, sy, sw, sh, if self.records_search_active { [0.10, 0.15, 0.21] } else { [0.065, 0.085, 0.11] }, screen);
        if self.records_search_active {
            ui.rect(sx, sy, sw, 1.5, [0.40, 0.65, 0.88], screen);
            ui.rect(sx, sy + sh - 1.5, sw, 1.5, [0.40, 0.65, 0.88], screen);
        }
        let search_label = if self.records_search.is_empty() {
            if self.records_search_active {
                "Search FormID / EDID / FULL / signature / plugin... _".to_owned()
            } else if self.records_browse.is_some() {
                "Search plugin records (Ctrl+F or /)".to_owned()
            } else {
                "Search conflicts (Ctrl+F or /)".to_owned()
            }
        } else {
            format!(
                "Search: {}{}",
                self.records_search,
                if self.records_search_active { "_" } else { "" }
            )
        };
        let search_label = ui.fit_text(&search_label, sw - 14.0, 0.90);
        ui.text(&search_label, sx + 7.0, sy + 5.0, 0.90, if self.records_search_active || !self.records_search.is_empty() { [1.0, 0.94, 0.78] } else { [0.48, 0.56, 0.65] }, screen);
        let (rx, ry, rw, rh) = records_refresh_rect(width);
        let refresh_hover = self.cursor.x as f32 >= rx && self.cursor.x as f32 <= rx + rw && self.cursor.y as f32 >= ry && self.cursor.y as f32 <= ry + rh;
        ui.rect(rx, ry, rw, rh, if self.records_busy { [0.12, 0.14, 0.17] } else if refresh_hover { [0.20, 0.32, 0.42] } else { [0.14, 0.20, 0.27] }, screen);
        ui.text(if self.records_busy { "INDEXING..." } else { "REFRESH" }, rx + 10.0, ry + 6.0, 0.88, [0.86, 0.93, 0.98], screen);
        let status = if self.records_busy {
            if progress_state.is_empty() { "Indexing plugins...".to_owned() } else { progress_state }
        } else if let Some(error) = &self.records_error {
            format!("Error: {error}")
        } else if let Some(browse) = &self.records_browse {
            let base_note = self
                .records_base
                .as_ref()
                .map(|base| format!(" | base: {}", base.plugin_name))
                .unwrap_or_default();
            format!(
                "{} | browser '{}': {} of {} | O edit/override | C clean | / search | B/Esc conflicts{}",
                self.records_status,
                browse.plugin_name,
                self.records_browse_filtered.len(),
                browse.records.len(),
                base_note
            )
        } else {
            let base_note = self
                .records_base
                .as_ref()
                .map(|base| format!(" | base: {}", base.plugin_name))
                .unwrap_or_default();
            format!(
                "{} | {} conflicts shown of {} | winner = last provider{}",
                self.records_status,
                self.records_filtered.len(),
                self.records_index.as_ref().map(|index| index.conflicts.len()).unwrap_or(0),
                base_note
            )
        };
        let status = ui.fit_text(&status, (width - RECORDS_PLUGIN_W - 24.0).max(80.0), 0.86);
        ui.text(&status, RECORDS_PLUGIN_W + 12.0, 62.0, 0.86, [0.68, 0.78, 0.86], screen);
        let Some(index) = &self.records_index else {
            ui.text(if self.records_busy { "Indexing active plugins; this may take a few seconds..." } else { "No index loaded. Press REFRESH or F5 to index active deployed plugins." }, RECORDS_PLUGIN_W + 16.0, RECORDS_LIST_TOP, 1.05, [0.82, 0.88, 0.94], screen);
            if let Some(error) = &self.records_error {
                let error = ui.fit_text(error, (width - RECORDS_PLUGIN_W - 32.0).max(80.0), 0.95);
                ui.text(&error, RECORDS_PLUGIN_W + 16.0, RECORDS_LIST_TOP + 24.0, 0.95, [1.0, 0.62, 0.48], screen);
            }
            return;
        };
        let list_x = RECORDS_PLUGIN_W + 12.0;
        let list_w = records_list_width(width);
        let detail_x = list_x + list_w + 10.0;
        let detail_w = (width - detail_x - 12.0).max(160.0);
        if let Some(browse) = &self.records_browse {
            let list_header = ui.fit_text(
                &format!("RECORDS ({})", self.records_browse_filtered.len()),
                list_w * 0.48,
                1.0,
            );
            ui.text(&list_header, list_x, RECORDS_LIST_HEADER_Y, 1.0, [0.80, 0.88, 0.95], screen);
            let legend = ui.fit_text("all records of mod plugin; B = conflicts", list_w * 0.50, 1.0);
            let legend_w = ui.text_width(&legend, 1.0);
            ui.text(&legend, list_x + list_w - legend_w, RECORDS_LIST_HEADER_Y, 1.0, [0.56, 0.66, 0.74], screen);
            let visible = self.records_conflict_visible(height);
            let max_scroll = self.records_browse_filtered.len().saturating_sub(visible);
            let start = self.records_scroll.min(max_scroll);
            if self.records_browse_filtered.is_empty() {
                ui.text("No matching records.", list_x, RECORDS_LIST_TOP, 0.95, [0.68, 0.74, 0.80], screen);
            }
            for row in 0..visible {
                let position = start + row;
                let Some(&record_index) = self.records_browse_filtered.get(position) else {
                    break;
                };
                let Some(record) = browse.records.get(record_index) else {
                    continue;
                };
                let row_y = RECORDS_LIST_TOP + row as f32 * RECORDS_ROW_H;
                let selected = position == self.records_selected;
                if selected {
                    ui.rect(list_x - 2.0, row_y - 1.0, list_w + 4.0, RECORDS_ROW_H - 1.0, [0.18, 0.26, 0.36], screen);
                }
                let name = record.editor_id.as_deref().or(record.full_name.as_deref()).unwrap_or("");
                let line = format!(
                    "{} {:08X} {}  @{}{}",
                    record.signature,
                    record.raw_form_id,
                    name,
                    record.offset,
                    if record.compressed { " [Z]" } else { "" }
                );
                let line = ui.fit_text(&line, list_w - 8.0, 0.86);
                ui.text(&line, list_x + 2.0, row_y + 3.0, 0.86, if selected { [1.0, 0.95, 0.78] } else { [0.84, 0.88, 0.93] }, screen);
            }
            ui.rect(detail_x - 6.0, RECORDS_LIST_TOP - 4.0, 1.0, height - RECORDS_LIST_TOP - 20.0, [0.20, 0.24, 0.30], screen);
            let Some(&record_index) = self.records_browse_filtered.get(self.records_selected) else {
                return;
            };
            let Some(summary) = browse.records.get(record_index) else {
                return;
            };
            let label_text = summary.editor_id.as_deref().or(summary.full_name.as_deref()).unwrap_or("(no name)");
            let heading = format!("{} {:08X}  {}", summary.signature, summary.raw_form_id, label_text);
            let heading = ui.fit_text(&heading, (detail_w - 160.0).max(80.0), 1.02);
            ui.text(&heading, detail_x, RECORDS_LIST_HEADER_Y, 1.02, [1.0, 0.94, 0.78], screen);
            let obx = detail_x + (detail_w - 152.0).max(0.0);
            let oby = RECORDS_LIST_HEADER_Y - 2.0;
            let ob_hover = self.cursor.x as f32 >= obx
                && self.cursor.x as f32 <= obx + 152.0
                && self.cursor.y as f32 >= oby
                && self.cursor.y as f32 <= oby + 20.0;
            ui.rect(obx, oby, 152.0, 20.0, if ob_hover { [0.18, 0.38, 0.52] } else { [0.14, 0.28, 0.40] }, screen);
            ui.rect(obx, oby, 3.0, 20.0, [0.48, 0.76, 0.98], screen);
            ui.text("EDIT OVERRIDE (O)", obx + 9.0, oby + 4.5, 0.82, [1.0, 0.96, 0.82], screen);
            let mut detail_y = RECORDS_LIST_TOP;
            ui.text(
                &format!(
                    "PLUGIN #{} {}  |  record @{} ({} stored byte(s), flags 0x{:08X}{})",
                    browse.plugin_order + 1,
                    browse.plugin_name,
                    summary.offset,
                    summary.stored_size,
                    summary.flags,
                    if summary.compressed { ", compressed" } else { "" }
                ),
                detail_x,
                detail_y,
                0.86,
                [0.72, 0.84, 0.92],
                screen,
            );
            detail_y += 18.0;
            ui.text(
                &format!(
                    "EDID: {}   FULL: {}  |  O opens reference/edit columns (base-game master -> you pick the mod source)",
                    summary.editor_id.as_deref().unwrap_or("-"),
                    summary.full_name.as_deref().unwrap_or("-")
                ),
                detail_x,
                detail_y,
                0.86,
                [0.72, 0.84, 0.92],
                screen,
            );
            detail_y += 22.0;
            if let Some((_, detail)) = &self.records_detail {
                let start_field = self.records_detail_scroll.min(detail.fields.len());
                let max_lines = ((height - detail_y - 20.0) / 18.0).floor().max(0.0) as usize;
                if detail.fields.is_empty() {
                    ui.text("(no subrecords)", detail_x, detail_y, 0.88, [0.72, 0.64, 0.52], screen);
                }
                for field in detail.fields.iter().skip(start_field).take(max_lines) {
                    let line = format!("{} [{}]  {}", field.signature, field.size, field.preview);
                    let line = ui.fit_text(&line, detail_w, 0.88);
                    ui.text(&line, detail_x, detail_y, 0.88, [0.86, 0.90, 0.94], screen);
                    detail_y += 18.0;
                }
                if start_field > 0 || detail.fields.len() > start_field + max_lines {
                    let range = format!(
                        "fields {}-{} / {}  (wheel to scroll)",
                        start_field + 1,
                        (start_field + max_lines).min(detail.fields.len()),
                        detail.fields.len()
                    );
                    ui.text(&range, detail_x, height - 20.0, 0.82, [0.58, 0.68, 0.76], screen);
                }
            }
            return;
        }
        let list_header = ui.fit_text(&format!("CONFLICTS ({})", self.records_filtered.len()), list_w * 0.48, 1.0);
        ui.text(&list_header, list_x, RECORDS_LIST_HEADER_Y, 1.0, [0.80, 0.88, 0.95], screen);
        let legend = ui.fit_text("base -> mod -> last wins", list_w * 0.50, 1.0);
        let legend_w = ui.text_width(&legend, 1.0);
        ui.text(&legend, list_x + list_w - legend_w, RECORDS_LIST_HEADER_Y, 1.0, [0.56, 0.66, 0.74], screen);
        let visible = self.records_conflict_visible(height);
        let max_scroll = self.records_filtered.len().saturating_sub(visible);
        let start = self.records_scroll.min(max_scroll);
        if self.records_filtered.is_empty() {
            ui.text("No matching conflicts.", list_x, RECORDS_LIST_TOP, 0.95, [0.68, 0.74, 0.80], screen);
        }
        for row in 0..visible {
            let position = start + row;
            let Some(&conflict_index) = self.records_filtered.get(position) else {
                break;
            };
            let Some(conflict) = index.conflicts.get(conflict_index) else {
                continue;
            };
            let row_y = RECORDS_LIST_TOP + row as f32 * RECORDS_ROW_H;
            let selected = position == self.records_selected;
            if selected {
                ui.rect(list_x - 2.0, row_y - 1.0, list_w + 4.0, RECORDS_ROW_H - 1.0, [0.18, 0.26, 0.36], screen);
            }
            let label_text = conflict.editor_id.as_deref().or(conflict.full_name.as_deref()).unwrap_or("");
            let winner_provider = conflict.providers.last();
            let winner = winner_provider.map(|provider| provider.plugin_name.as_str()).unwrap_or("?");
            let mut markers = String::new();
            if winner_provider.is_some_and(|provider| provider.itm) {
                markers.push_str(" [ITM]");
            }
            if winner_provider.is_some_and(|provider| provider.udr) {
                markers.push_str(" [UDR]");
            }
            let line = format!(
                "{} {} {}  [{}]  -> {}{}",
                conflict.signature,
                conflict.key,
                label_text,
                conflict.providers.len(),
                winner,
                markers
            );
            let line = ui.fit_text(&line, list_w - 8.0, 0.86);
            ui.text(&line, list_x + 2.0, row_y + 3.0, 0.86, if selected { [1.0, 0.95, 0.78] } else { [0.84, 0.88, 0.93] }, screen);
        }
        // Detail panel.
        ui.rect(detail_x - 6.0, RECORDS_LIST_TOP - 4.0, 1.0, height - RECORDS_LIST_TOP - 20.0, [0.20, 0.24, 0.30], screen);
        let Some(&conflict_index) = self.records_filtered.get(self.records_selected) else {
            return;
        };
        let Some(conflict) = index.conflicts.get(conflict_index) else {
            return;
        };
        let label_text = conflict.editor_id.as_deref().or(conflict.full_name.as_deref()).unwrap_or("(no name)");
        let heading = format!("{}  {}  -  {}", conflict.signature, conflict.key, label_text);
        let heading = ui.fit_text(&heading, (detail_w - 160.0).max(80.0), 1.02);
        ui.text(&heading, detail_x, RECORDS_LIST_HEADER_Y, 1.02, [1.0, 0.94, 0.78], screen);
        let obx = detail_x + (detail_w - 152.0).max(0.0);
        let oby = RECORDS_LIST_HEADER_Y - 2.0;
        let ob_hover = self.cursor.x as f32 >= obx
            && self.cursor.x as f32 <= obx + 152.0
            && self.cursor.y as f32 >= oby
            && self.cursor.y as f32 <= oby + 20.0;
        ui.rect(obx, oby, 152.0, 20.0, if ob_hover { [0.18, 0.38, 0.52] } else { [0.14, 0.28, 0.40] }, screen);
        ui.rect(obx, oby, 3.0, 20.0, [0.48, 0.76, 0.98], screen);
        ui.text("CREATE OVERRIDE (O)", obx + 9.0, oby + 4.5, 0.82, [1.0, 0.96, 0.82], screen);
        let mut detail_y = RECORDS_LIST_TOP;
        let selected_provider_index = self
            .records_provider_selected
            .min(conflict.providers.len().saturating_sub(1));
        let provider_lines: Vec<String> = conflict
            .providers
            .iter()
            .enumerate()
            .map(|(provider_index, provider)| {
                format!(
                    "{} {}. #{} {} (raw {:08X}){}{}{}",
                    if provider_index == selected_provider_index { ">" } else { " " },
                    provider_index + 1,
                    provider.plugin_order + 1,
                    provider.plugin_name,
                    provider.raw_form_id,
                    if provider_index + 1 == conflict.providers.len() { " [WINNER]" } else { "" },
                    if provider.itm { " [ITM]" } else { "" },
                    if provider.udr { " [UDR]" } else { "" }
                )
            })
            .collect();
        ui.text("PROVIDERS (click or [ ] select; last wins)", detail_x, detail_y, 0.88, [0.72, 0.84, 0.92], screen);
        detail_y += 18.0;
        for (provider_index, line) in provider_lines.iter().enumerate() {
            if detail_y + 17.0 > height - 20.0 {
                break;
            }
            let selected_provider = provider_index == selected_provider_index;
            if selected_provider {
                ui.rect(detail_x - 2.0, detail_y - 1.0, detail_w + 4.0, 17.0, [0.18, 0.25, 0.34], screen);
            }
            let is_winner = provider_index + 1 == provider_lines.len();
            let line = ui.fit_text(line, detail_w, 0.88);
            ui.text(&line, detail_x, detail_y, 0.88, if selected_provider { [1.0, 0.95, 0.78] } else if is_winner { [0.72, 0.96, 0.78] } else { [0.80, 0.86, 0.92] }, screen);
            detail_y += 18.0;
        }
        detail_y += 6.0;
        if let Some((_, detail)) = &self.records_detail {
            let selected_provider = conflict.providers.get(selected_provider_index);
            let source = selected_provider
                .map(|provider| format!("#{} {}", provider.plugin_order + 1, provider.plugin_name))
                .unwrap_or_else(|| "?".to_owned());
            ui.text(
                &format!(
                    "SELECTED RECORD ({source})  {}  raw {:08X}  flags 0x{:08X}{}",
                    detail.signature,
                    detail.raw_form_id,
                    detail.flags,
                    if detail.compressed { "  compressed" } else { "" }
                ),
                detail_x,
                detail_y,
                0.88,
                [0.72, 0.84, 0.92],
                screen,
            );
            detail_y += 18.0;
            if let Some(provider) = selected_provider {
                let plugin_clean = index
                    .plugins
                    .iter()
                    .find(|plugin| plugin.order == provider.plugin_order)
                    .map(|plugin| (plugin.itm_count, plugin.udr_count))
                    .unwrap_or((0, 0));
                if provider.itm {
                    ui.text(
                        "ITM: identical to owner/master (no effect)",
                        detail_x,
                        detail_y,
                        0.88,
                        [1.0, 0.74, 0.40],
                        screen,
                    );
                    detail_y += 18.0;
                }
                if provider.udr {
                    ui.text(
                        "UDR: deleted reference record (Deleted flag 0x20)",
                        detail_x,
                        detail_y,
                        0.88,
                        [1.0, 0.62, 0.44],
                        screen,
                    );
                    detail_y += 18.0;
                }
                if plugin_clean.0 > 0 || plugin_clean.1 > 0 {
                    ui.text(
                        &format!(
                            "Press C to clean '{}': remove {} ITM, fix {} UDR (new PATCHES mod)",
                            provider.plugin_name, plugin_clean.0, plugin_clean.1
                        ),
                        detail_x,
                        detail_y,
                        0.88,
                        [0.72, 0.90, 1.0],
                        screen,
                    );
                    detail_y += 18.0;
                }
                if let Some(base) = &self.records_base {
                    let batch_count = self
                        .records_filtered
                        .iter()
                        .filter(|&&conflict_index| {
                            index
                                .conflicts
                                .get(conflict_index)
                                .is_some_and(|entry| {
                                    entry.providers.iter().any(|candidate| {
                                        candidate.plugin_order == provider.plugin_order
                                    })
                                })
                        })
                        .count();
                    let hint = ui.fit_text(
                        &format!(
                            "Press P twice: batch append '{}' for {} filtered conflict(s) into base '{}'",
                            provider.plugin_name, batch_count, base.plugin_name
                        ),
                        detail_w,
                        0.86,
                    );
                    ui.text(&hint, detail_x, detail_y, 0.86, [0.80, 0.84, 1.0], screen);
                    detail_y += 18.0;
                }
            }
            let start_field = self.records_detail_scroll.min(detail.fields.len());
            let max_lines = ((height - detail_y - 20.0) / 18.0).floor().max(0.0) as usize;
            if detail.fields.is_empty() {
                ui.text(
                    "(no subrecords: empty or deleted override record)",
                    detail_x,
                    detail_y,
                    0.88,
                    [0.72, 0.64, 0.52],
                    screen,
                );
            }
            for field in detail.fields.iter().skip(start_field).take(max_lines) {
                let line = format!(
                    "{} [{}]  {}",
                    field.signature, field.size, field.preview
                );
                let line = ui.fit_text(&line, detail_w, 0.88);
                ui.text(&line, detail_x, detail_y, 0.88, [0.86, 0.90, 0.94], screen);
                detail_y += 18.0;
            }
            if start_field > 0 || detail.fields.len() > start_field + max_lines {
                let range = format!(
                    "fields {}-{} / {}  (wheel to scroll)",
                    start_field + 1,
                    (start_field + max_lines).min(detail.fields.len()),
                    detail.fields.len()
                );
                ui.text(&range, detail_x, height - 20.0, 0.82, [0.58, 0.68, 0.76], screen);
            }
        }
    }

    fn clean_selected_plugin_itm(&mut self) {
        if let Some(browse) = self.records_browse.clone() {
            self.clean_plugin_by_order(browse.plugin_order);
            return;
        }
        let Some(index) = &self.records_index else {
            self.records_status = "no Records index loaded".to_owned();
            return;
        };
        let Some(&conflict_index) = self.records_filtered.get(self.records_selected) else {
            if let Some(order) = self.records_plugin_filter {
                self.clean_plugin_by_order(order);
            } else {
                self.records_status =
                    "select a conflict/provider or filter a plugin first".to_owned();
            }
            return;
        };
        let Some(conflict) = index.conflicts.get(conflict_index) else {
            return;
        };
        if conflict.providers.is_empty() {
            return;
        }
        let provider_index = self
            .records_provider_selected
            .min(conflict.providers.len() - 1);
        let Some(provider) = conflict.providers.get(provider_index) else {
            return;
        };
        self.clean_plugin_by_order(provider.plugin_order);
    }

    fn clean_plugin_by_order(&mut self, plugin_order: usize) {
        let Some(index) = &self.records_index else {
            self.records_status = "no Records index loaded".to_owned();
            return;
        };
        let Some(plugin) = index
            .plugins
            .iter()
            .find(|plugin| plugin.order == plugin_order)
            .cloned()
        else {
            self.records_status = "selected provider plugin not found in index".to_owned();
            return;
        };
        if plugin.base_game {
            self.records_status = format!(
                "refusing to clean official base plugin '{}' (select a mod plugin)",
                plugin.name
            );
            return;
        }
        let itm_offsets: std::collections::HashSet<u64> = index
            .conflicts
            .iter()
            .flat_map(|conflict| conflict.providers.iter())
            .filter(|provider| provider.plugin_order == plugin.order && provider.itm)
            .map(|provider| provider.offset)
            .collect();
        let udr_offsets: std::collections::HashSet<u64> = index
            .udr_offsets
            .get(&plugin.order)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        if itm_offsets.is_empty() && udr_offsets.is_empty() {
            self.records_status = format!(
                "no ITM or UDR records found for '{}'; nothing to clean",
                plugin.name
            );
            return;
        }
        let source_path = std::path::PathBuf::from(&plugin.path);
        let plugin_name = plugin.name.clone();
        let profile_name = self.mods_profile_name().unwrap_or_default();
        let mod_name = format!("Cleaned {plugin_name}");
        let temp_dir = std::env::temp_dir().join(format!(
            "modsmith-gui-clean-itm-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let result = (|| -> Result<String, String> {
            std::fs::create_dir_all(&temp_dir).map_err(|error| error.to_string())?;
            let cleaned_plugin = temp_dir.join(&plugin_name);
            let report = records::clean_plugin_records(
                &source_path,
                &cleaned_plugin,
                &itm_offsets,
                &udr_offsets,
            )
            .map_err(|error| error.to_string())?;
            let zip_path = temp_dir.join("cleaned.zip");
            let file = std::fs::File::create(&zip_path).map_err(|error| error.to_string())?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer
                .start_file(format!("Data/{plugin_name}"), options)
                .map_err(|error| error.to_string())?;
            let mut source =
                std::fs::File::open(&cleaned_plugin).map_err(|error| error.to_string())?;
            std::io::copy(&mut source, &mut writer).map_err(|error| error.to_string())?;
            writer.finish().map_err(|error| error.to_string())?;
            let store = Store::open_default().map_err(|error| error.to_string())?;
            let outcome = store
                .add_archive(&zip_path, Some(&mod_name))
                .map_err(|error| error.to_string())?;
            let record = store
                .set_category(&outcome.record.id, Some("PATCHES"))
                .map_err(|error| error.to_string())?;
            let mut enabled_note = String::new();
            if !profile_name.is_empty() {
                store
                    .enable_mod_last(&profile_name, &record.id)
                    .map_err(|error| error.to_string())?;
                enabled_note = format!(", enabled last in '{profile_name}'");
            }
            Ok(format!(
                "created cleaned mod {} '{}': removed {} ITM record(s), fixed {} UDR reference(s) ({} byte(s) saved, {} group(s) pruned) from '{}'{}; run Deploy + Sync Plugins, then F5",
                record.id,
                record.name,
                report.removed_records,
                report.udr_fixed,
                report.bytes_before.saturating_sub(report.bytes_after),
                report.removed_groups,
                plugin_name,
                enabled_note
            ))
        })();
        let _ = std::fs::remove_dir_all(&temp_dir);
        match result {
            Ok(message) => {
                self.refresh_mods();
                self.records_status = message.clone();
                self.mods_status = message;
            }
            Err(error) => {
                self.records_status = format!("clean ITM failed: {error}");
            }
        }
    }

    fn handle_batch_append_key(&mut self) {
        if self.records_browse.is_some() {
            self.records_batch_confirm = None;
            self.records_status =
                "batch append (P) works in the conflict view; press B or Esc to leave the record browser"
                    .to_owned();
            return;
        }
        let Some(base) = self.records_base.clone() else {
            self.records_status =
                "no active base plugin; press Ctrl+N to create an empty base first".to_owned();
            return;
        };
        let Some(index) = &self.records_index else {
            self.records_status = "no Records index loaded".to_owned();
            return;
        };
        let Some(&conflict_index) = self.records_filtered.get(self.records_selected) else {
            self.records_status = "select a conflict first".to_owned();
            return;
        };
        let Some(conflict) = index.conflicts.get(conflict_index) else {
            return;
        };
        if conflict.providers.is_empty() {
            return;
        }
        let provider_index = self
            .records_provider_selected
            .min(conflict.providers.len() - 1);
        let Some(provider) = conflict.providers.get(provider_index) else {
            return;
        };
        let source_order = provider.plugin_order;
        let source_name = provider.plugin_name.clone();
        let count = self
            .records_filtered
            .iter()
            .filter(|&&index_value| {
                index
                    .conflicts
                    .get(index_value)
                    .is_some_and(|entry| {
                        entry
                            .providers
                            .iter()
                            .any(|candidate| candidate.plugin_order == source_order)
                    })
            })
            .count();
        if count == 0 {
            self.records_batch_confirm = None;
            self.records_status = format!(
                "no filtered conflicts provide a record from '{source_name}'"
            );
            return;
        }
        if self.records_batch_confirm != Some((source_order, count)) {
            self.records_batch_confirm = Some((source_order, count));
            self.records_status = format!(
                "press P again to append/replace '{}' records from {} filtered conflict(s) into base '{}' (ITM providers skipped; base masters must be compatible)",
                source_name, count, base.plugin_name
            );
            return;
        }
        self.records_batch_confirm = None;
        self.batch_append_filtered_conflicts(source_order);
    }

    fn batch_append_filtered_conflicts(&mut self, source_plugin_order: usize) {
        let Some(index) = &self.records_index else {
            self.records_status = "no Records index loaded".to_owned();
            return;
        };
        let Some(base) = self.records_base.clone() else {
            self.records_status =
                "no active base plugin; press Ctrl+N to create an empty base first".to_owned();
            return;
        };
        let Some(plugin) = index
            .plugins
            .iter()
            .find(|plugin| plugin.order == source_plugin_order)
            .cloned()
        else {
            self.records_status = "batch source plugin not found in index".to_owned();
            return;
        };
        if plugin.base_game {
            self.records_status =
                "select a mod provider as the batch source (official base plugins are refused)"
                    .to_owned();
            return;
        }
        let candidates: Vec<(u64, bool)> = self
            .records_filtered
            .iter()
            .filter_map(|&conflict_index| {
                let conflict = index.conflicts.get(conflict_index)?;
                conflict
                    .providers
                    .iter()
                    .find(|provider| provider.plugin_order == source_plugin_order)
                    .map(|provider| (provider.offset, provider.itm))
            })
            .collect();
        if candidates.is_empty() {
            self.records_status = format!(
                "no filtered conflicts provide a record from '{}'",
                plugin.name
            );
            return;
        }
        let source_path = std::path::PathBuf::from(&plugin.path);
        let source_name = plugin.name.clone();
        let temp_dir = std::env::temp_dir().join(format!(
            "modsmith-gui-batch-override-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let result = (|| -> Result<String, String> {
            std::fs::create_dir_all(&temp_dir).map_err(|error| error.to_string())?;
            let store = Store::open_default().map_err(|error| error.to_string())?;
            let base_path = store.mod_content_path(&base.mod_id, &base.plugin_name);
            if !base_path.is_file() {
                return Err(format!(
                    "base plugin file '{}' not found in mod {} '{}'",
                    base.plugin_name, base.mod_id, base.mod_name
                ));
            }
            let working = temp_dir.join(&base.plugin_name);
            std::fs::copy(&base_path, &working).map_err(|error| error.to_string())?;
            let mut appended = 0usize;
            let mut replaced = 0usize;
            let mut skipped_itm = 0usize;
            let mut errors = 0usize;
            let mut first_error: Option<String> = None;
            let mut total_records = 0usize;
            for (offset, is_itm) in candidates {
                if is_itm {
                    skipped_itm += 1;
                    continue;
                }
                let raw = match records::read_raw_record(Path::new(&source_path), offset) {
                    Ok(raw) => raw,
                    Err(error) => {
                        errors += 1;
                        first_error.get_or_insert_with(|| format!("offset {offset}: {error}"));
                        continue;
                    }
                };
                let flags = raw.flags;
                let fields: Vec<plugin::OverrideField> = raw
                    .fields
                    .into_iter()
                    .map(|field| plugin::OverrideField {
                        signature: field.signature,
                        data: field.data,
                    })
                    .collect();
                match plugin::append_record_override_plugin(
                    &working,
                    &source_path,
                    offset,
                    flags,
                    &fields,
                    Some("ModSmith"),
                ) {
                    Ok(report) => {
                        if report.replaced {
                            replaced += 1;
                        } else {
                            appended += 1;
                        }
                        total_records = report.total_records;
                    }
                    Err(error) => {
                        errors += 1;
                        first_error.get_or_insert_with(|| error.to_string());
                    }
                }
            }
            if appended + replaced == 0 {
                return Err(format!(
                    "nothing appended ({} ITM skipped, {} error(s){})",
                    skipped_itm,
                    errors,
                    first_error
                        .map(|error| format!("; first: {error}"))
                        .unwrap_or_default()
                ));
            }
            let bytes = std::fs::read(&working).map_err(|error| error.to_string())?;
            let record = store
                .write_mod_file(&base.mod_id, &base.plugin_name, &bytes)
                .map_err(|error| error.to_string())?;
            let error_note = if errors == 0 {
                String::new()
            } else {
                format!(
                    ", {} error(s){}",
                    errors,
                    first_error
                        .map(|error| format!(" (first: {error})"))
                        .unwrap_or_default()
                )
            };
            Ok(format!(
                "batch updated base mod {} '{}': appended {}, replaced {}, skipped {} ITM{} from '{}' ({} record(s) total); run Deploy + Sync Plugins, then F5",
                record.id,
                record.name,
                appended,
                replaced,
                skipped_itm,
                error_note,
                source_name,
                total_records
            ))
        })();
        let _ = std::fs::remove_dir_all(&temp_dir);
        match result {
            Ok(message) => {
                self.refresh_mods();
                self.records_status = message.clone();
                self.mods_status = message;
            }
            Err(error) => {
                self.records_status = format!("batch append failed: {error}");
            }
        }
    }

    fn create_empty_base_plugin(&mut self, raw_name: &str) {
        let plugin_name = raw_name.trim();
        if !valid_plugin_filename(plugin_name) {
            self.records_status =
                "plugin filename must be a plain name ending in .esp or .esl".to_owned();
            return;
        }
        if records::is_official_base_plugin(plugin_name) {
            self.records_status = format!(
                "refusing to use official base plugin filename '{}'; choose another name",
                plugin_name
            );
            return;
        }
        let Some(profile_name) = self.mods_profile_name() else {
            self.records_status = "no profile selected".to_owned();
            return;
        };
        if let Ok(store) = Store::open_default()
            && let Ok(mods) = store.list_mods()
        {
            let base_mod_name = format!("Base {plugin_name}");
            if let Some(existing) = mods.iter().find(|record| {
                record.name.eq_ignore_ascii_case(&base_mod_name)
                    && record
                        .files
                        .iter()
                        .any(|file| file.path.eq_ignore_ascii_case(plugin_name))
            }) {
                let target = RecordsBaseTarget {
                    mod_id: existing.id.clone(),
                    mod_name: existing.name.clone(),
                    plugin_name: plugin_name.to_owned(),
                };
                save_records_base_target(&target);
                self.records_base = Some(target.clone());
                let message = format!(
                    "resumed existing base mod {} '{}' with Data/{}; overrides (O) append/replace records here (T toggles new mod)",
                    target.mod_id, target.mod_name, target.plugin_name
                );
                self.records_status = message.clone();
                self.mods_status = message;
                return;
            }
        }
        if let Some(index) = &self.records_index
            && let Some(existing) = index
                .plugins
                .iter()
                .find(|plugin| plugin.name.eq_ignore_ascii_case(plugin_name))
        {
            self.records_status = format!(
                "plugin '{}' is already active; choose another filename for a new empty base",
                existing.name
            );
            return;
        }
        let temp_dir = std::env::temp_dir().join(format!(
            "modsmith-gui-base-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let mod_name = format!("Base {plugin_name}");
        let result = (|| -> Result<(String, String, usize, String), String> {
            std::fs::create_dir_all(&temp_dir).map_err(|error| error.to_string())?;
            let store = Store::open_default().map_err(|error| error.to_string())?;
            let mods = store.list_mods().map_err(|error| error.to_string())?;
            if let Some(existing) = mods.iter().find(|record| {
                record
                    .files
                    .iter()
                    .any(|file| file.path.eq_ignore_ascii_case(plugin_name))
            }) {
                return Err(format!(
                    "plugin filename '{plugin_name}' already exists in store mod {} '{}'; choose another name",
                    existing.id, existing.name
                ));
            }
            let plugin_temp = temp_dir.join(plugin_name);
            let report = plugin::write_empty_plugin(&plugin_temp, Some("ModSmith"))
                .map_err(|error| error.to_string())?;
            let zip_path = temp_dir.join("base.zip");
            let file = std::fs::File::create(&zip_path).map_err(|error| error.to_string())?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer
                .start_file(format!("Data/{plugin_name}"), options)
                .map_err(|error| error.to_string())?;
            let mut source =
                std::fs::File::open(&plugin_temp).map_err(|error| error.to_string())?;
            std::io::copy(&mut source, &mut writer).map_err(|error| error.to_string())?;
            writer.finish().map_err(|error| error.to_string())?;
            let outcome = store
                .add_archive(&zip_path, Some(&mod_name))
                .map_err(|error| error.to_string())?;
            let record = store
                .set_category(&outcome.record.id, Some("PATCHES"))
                .map_err(|error| error.to_string())?;
            store
                .enable_mod_last(&profile_name, &record.id)
                .map_err(|error| error.to_string())?;
            Ok((
                record.id,
                record.name,
                report.bytes,
                format!(", enabled last in '{profile_name}'"),
            ))
        })();
        let _ = std::fs::remove_dir_all(&temp_dir);
        match result {
            Ok((mod_id, record_name, bytes, enabled_note)) => {
                let target = RecordsBaseTarget {
                    mod_id: mod_id.clone(),
                    mod_name: record_name.clone(),
                    plugin_name: plugin_name.to_owned(),
                };
                save_records_base_target(&target);
                self.records_base = Some(target);
                self.refresh_mods();
                let message = format!(
                    "created empty base mod {} '{}' with Data/{} ({} byte(s), 0 records) in category PATCHES{}; run Deploy + Sync Plugins, then F5; overrides (O) now append to this base (T toggles new mod)",
                    mod_id, record_name, plugin_name, bytes, enabled_note
                );
                self.records_status = message.clone();
                self.mods_status = message;
            }
            Err(error) => {
                self.records_status = format!("create empty base failed: {error}");
            }
        }
    }

    fn open_override_dialog(&mut self) {
        self.records_batch_confirm = None;
        if self.records_browse.is_some() {
            self.open_override_dialog_for_browse();
            return;
        }
        let Some(index) = &self.records_index else {
            self.records_status = "no Records index loaded".to_owned();
            return;
        };
        let Some(&conflict_index) = self.records_filtered.get(self.records_selected) else {
            self.records_status = "select a conflict first".to_owned();
            return;
        };
        let Some(conflict) = index.conflicts.get(conflict_index).cloned() else {
            return;
        };
        if conflict.providers.is_empty() {
            return;
        }
        let provider_index = self
            .records_provider_selected
            .min(conflict.providers.len() - 1);
        self.open_override_dialog_for(conflict, provider_index);
    }

    fn open_override_dialog_for_browse(&mut self) {
        let Some(browse) = self.records_browse.clone() else {
            return;
        };
        let Some(&record_index) = self.records_browse_filtered.get(self.records_selected) else {
            self.records_status = "select a record first".to_owned();
            return;
        };
        let Some(summary) = browse.records.get(record_index).cloned() else {
            return;
        };
        let Some(index) = &self.records_index else {
            self.records_status = "no Records index loaded".to_owned();
            return;
        };
        let existing = index.conflicts.iter().find_map(|conflict| {
            conflict
                .providers
                .iter()
                .position(|provider| {
                    provider.plugin_order == browse.plugin_order
                        && provider.offset == summary.offset
                })
                .map(|provider_index| (conflict.clone(), provider_index))
        });
        if let Some((conflict, provider_index)) = existing {
            self.open_override_dialog_for(conflict, provider_index);
            return;
        }
        let conflict = records::ConflictRecord {
            key: format!(
                "{}:{:06X}",
                browse.plugin_name,
                summary.raw_form_id & 0x00FF_FFFF
            ),
            signature: summary.signature.clone(),
            editor_id: summary.editor_id.clone(),
            full_name: summary.full_name.clone(),
            providers: vec![records::RecordProvider {
                plugin_order: browse.plugin_order,
                plugin_name: browse.plugin_name.clone(),
                signature: summary.signature,
                raw_form_id: summary.raw_form_id,
                offset: summary.offset,
                stored_size: summary.stored_size,
                flags: summary.flags,
                compressed: summary.compressed,
                editor_id: summary.editor_id,
                full_name: summary.full_name,
                itm: false,
                udr: false,
            }],
        };
        self.open_override_dialog_for(conflict, 0);
    }

    fn open_override_dialog_for(&mut self, conflict: records::ConflictRecord, provider_index: usize) {
        let Some(index) = &self.records_index else {
            self.records_status = "no Records index loaded".to_owned();
            return;
        };
        if conflict.providers.is_empty() {
            return;
        }
        let provider_index = provider_index.min(conflict.providers.len() - 1);
        let Some(source_provider) = conflict.providers.get(provider_index) else {
            return;
        };
        let Some(source_plugin) = index
            .plugins
            .iter()
            .find(|plugin| plugin.order == source_provider.plugin_order)
        else {
            self.records_status = "source plugin not found in index".to_owned();
            return;
        };
        let mut raw_records = Vec::with_capacity(conflict.providers.len());
        for provider in &conflict.providers {
            let Some(plugin) = index
                .plugins
                .iter()
                .find(|plugin| plugin.order == provider.plugin_order)
            else {
                self.records_status = "provider plugin not found in index".to_owned();
                return;
            };
            match records::read_raw_record(Path::new(&plugin.path), provider.offset) {
                Ok(raw) => raw_records.push(raw),
                Err(error) => {
                    self.records_status = format!(
                        "could not read record from '{}' for comparison: {error}",
                        provider.plugin_name
                    );
                    return;
                }
            }
        }
        let raw = raw_records[provider_index].clone();
        let fields_raw: Vec<Vec<records::RawSubrecord>> = raw_records
            .iter()
            .map(|record| record.fields.clone())
            .collect();
        let columns = compare_columns_from_fields(&conflict, fields_raw, &index.plugins);
        let owner = conflict.key.split(':').next().unwrap_or("Record").to_owned();
        let source_order = source_provider.plugin_order;
        let (columns, reference_col, source_col, reference_locked) =
            arrange_compare_columns(&owner, columns, source_order, None);
        let field_rows = rebuild_compare_rows(&columns, reference_col, source_col);
        let source_plugin_path = source_plugin.path.clone();
        let source_plugin_name = source_plugin.name.clone();
        let source_plugin_order = source_provider.plugin_order;
        let source_offset = source_provider.offset;
        let stem = owner.rsplit_once('.').map(|(name, _)| name).unwrap_or(&owner);
        let clean: String = stem
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let mut plugin_name = format!("{}_Override.esp", clean.trim_matches('_'));
        if plugin_name.len() > 80 {
            plugin_name.truncate(71);
            plugin_name.push_str("_Override.esp");
        }
        if plugin_name.starts_with('_') {
            plugin_name = format!("Record{plugin_name}");
        }
        let new_plugin_name = plugin_name.clone();
        let base = self.records_base.clone();
        let append_to_base = base.is_some();
        if let Some(base) = &base {
            plugin_name = base.plugin_name.clone();
        }
        let fields = raw
            .fields
            .into_iter()
            .map(|field| {
                let text_mode = override_field_is_text(&field.data);
                OverrideFieldState {
                    signature: field.signature,
                    original: field.data.clone(),
                    data: field.data,
                    text_mode,
                    added: false,
                }
            })
            .collect();
        self.records_search_active = false;
        self.override_dialog = Some(OverrideDialog {
            source_plugin_order,
            source_plugin_name,
            source_plugin_path,
            source_offset,
            record_key: conflict.key.clone(),
            signature: raw.signature,
            flags_hex: format!("0x{:08X}", raw.flags),
            plugin_name,
            base,
            append_to_base,
            new_plugin_name,
            fields,
            owner_name: owner,
            columns,
            field_rows,
            reference_col,
            reference_locked,
            source_col,
            selected: 0,
            scroll: 0,
            edit_buffer: None,
            add_buffer: None,
            message: String::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        });
    }

    fn start_override_edit(&mut self) {
        let Some(dialog) = self.override_dialog.as_mut() else {
            return;
        };
        dialog.message.clear();
        if dialog.selected == 0 && dialog.append_to_base {
            dialog.message =
                "press T to target a new mod instead of appending to the base plugin".to_owned();
            return;
        }
        if dialog.selected >= 2 {
            let row_index = dialog.selected - 2;
            let Some(row) = dialog.field_rows.get(row_index) else {
                return;
            };
            let Some(field_index) = row.source_field else {
                let snapshot = override_snapshot(dialog);
                let result = add_missing_field_to_source(dialog, row_index);
                match result {
                    Ok((message, new_index)) => {
                        push_override_undo(dialog, snapshot);
                        dialog.selected = 2 + new_index;
                        dialog.scroll = dialog.scroll.min(new_index);
                        dialog.message = message;
                    }
                    Err(message) => dialog.message = message,
                }
                return;
            };
            let Some(field) = dialog.fields.get(field_index) else {
                return;
            };
            dialog.edit_buffer = Some(if field.text_mode {
                override_field_text(&field.data)
            } else {
                override_field_hex(&field.data)
            });
            return;
        }
        dialog.edit_buffer = Some(match dialog.selected {
            0 => dialog.plugin_name.clone(),
            1 => dialog.flags_hex.clone(),
            _ => return,
        });
    }

    fn apply_override_edit(&mut self) {
        let Some(dialog) = self.override_dialog.as_mut() else {
            return;
        };
        let Some(buffer) = dialog.edit_buffer.clone() else {
            return;
        };
        let snapshot = override_snapshot(dialog);
        let mut error = None;
        match dialog.selected {
            0 => {
                let name = buffer.trim();
                if !valid_plugin_filename(name) {
                    error = Some("plugin filename must be a plain name ending in .esp or .esl".to_owned());
                } else {
                    dialog.plugin_name = name.to_owned();
                    dialog.new_plugin_name = name.to_owned();
                }
            }
            1 => {
                let trimmed = buffer
                    .trim()
                    .trim_start_matches("0x")
                    .trim_start_matches("0X");
                match u32::from_str_radix(trimmed, 16) {
                    Ok(flags) => dialog.flags_hex = format!("0x{flags:08X}"),
                    Err(_) => error = Some("flags must be 8 hexadecimal digits (e.g. 0x00000000)".to_owned()),
                }
            }
            row => {
                let Some(field_index) = dialog
                    .field_rows
                    .get(row - 2)
                    .and_then(|field_row| field_row.source_field)
                else {
                    return;
                };
                let Some(field) = dialog.fields.get_mut(field_index) else {
                    return;
                };
                if field.text_mode {
                    if !buffer.is_ascii() || buffer.chars().any(char::is_control) {
                        error = Some("text fields accept ASCII printable characters only".to_owned());
                    } else {
                        let mut data = buffer.into_bytes();
                        data.push(0);
                        field.data = data;
                    }
                } else {
                    let cleaned: String = buffer
                        .chars()
                        .filter(|ch| !ch.is_whitespace())
                        .collect();
                    let parsed = if cleaned.len().is_multiple_of(2) {
                        (0..cleaned.len())
                            .step_by(2)
                            .map(|index| u8::from_str_radix(&cleaned[index..index + 2], 16))
                            .collect::<std::result::Result<Vec<u8>, _>>()
                            .ok()
                    } else {
                        None
                    };
                    match parsed {
                        Some(data) if data.len() == field.original.len() => field.data = data,
                        Some(data) => {
                            error = Some(format!(
                                "binary field must keep {} byte(s) (got {})",
                                field.original.len(),
                                data.len()
                            ));
                        }
                        None => error = Some("binary field must be hexadecimal bytes".to_owned()),
                    }
                }
            }
        }
        if let Some(error) = error {
            dialog.message = error;
        } else {
            sync_source_compare_fields(dialog);
            push_override_undo(dialog, snapshot);
            dialog.edit_buffer = None;
            dialog.message.clear();
        }
    }

    fn apply_override_add_field(&mut self) {
        let Some(dialog) = self.override_dialog.as_mut() else {
            return;
        };
        let Some(buffer) = dialog.add_buffer.clone() else {
            return;
        };
        let (signature, data, text_mode) = match parse_added_override_field(&buffer) {
            Ok(parsed) => parsed,
            Err(error) => {
                dialog.message = format!("add field: {error}");
                return;
            }
        };
        let snapshot = override_snapshot(dialog);
        let occurrence = dialog
            .fields
            .iter()
            .filter(|field| field.signature == signature)
            .count();
        let data_len = data.len();
        dialog.fields.push(OverrideFieldState {
            signature: signature.clone(),
            original: data.clone(),
            data,
            text_mode,
            added: true,
        });
        sync_source_compare_fields(dialog);
        let reference_col = dialog.reference_col;
        let source_col = dialog.source_col;
        dialog.field_rows = rebuild_compare_rows(&dialog.columns, reference_col, source_col);
        let new_index = dialog
            .field_rows
            .iter()
            .position(|row| row.signature == signature && row.occurrence == occurrence)
            .unwrap_or_else(|| dialog.field_rows.len().saturating_sub(1));
        push_override_undo(dialog, snapshot);
        dialog.add_buffer = None;
        dialog.selected = if dialog.field_rows.is_empty() {
            1
        } else {
            2 + new_index.min(dialog.field_rows.len() - 1)
        };
        let visible = self
            .state
            .as_ref()
            .map(|state| override_visible_rows(state.height))
            .unwrap_or(10);
        if new_index < dialog.scroll {
            dialog.scroll = new_index;
        } else if new_index >= dialog.scroll + visible {
            dialog.scroll = new_index + 1 - visible;
        }
        let max_scroll = dialog.field_rows.len().saturating_sub(visible);
        dialog.scroll = dialog.scroll.min(max_scroll);
        dialog.message = format!(
            "added new subrecord {} [{} byte(s)] to editable override copy; Ctrl+Z undoes, Enter edits, Ctrl+S saves",
            signature, data_len
        );
    }

    fn save_override_dialog(&mut self) {
        let Some(dialog) = self.override_dialog.clone() else {
            return;
        };
        if dialog.append_to_base {
            if dialog.base.is_none() {
                if let Some(d) = self.override_dialog.as_mut() {
                    d.message = "no active base plugin target".to_owned();
                }
                return;
            }
        } else if !valid_plugin_filename(dialog.plugin_name.trim()) {
            if let Some(d) = self.override_dialog.as_mut() {
                d.message =
                    "plugin filename must be a plain name ending in .esp or .esl".to_owned();
            }
            return;
        }
        let flags_text = dialog
            .flags_hex
            .trim()
            .trim_start_matches("0x")
            .trim_start_matches("0X");
        let Ok(flags) = u32::from_str_radix(flags_text, 16) else {
            if let Some(d)=self.override_dialog.as_mut(){d.message="invalid record flags".to_owned();}
            return;
        };
        let fields: Vec<plugin::OverrideField> = dialog
            .fields
            .iter()
            .map(|field| plugin::OverrideField {
                signature: field.signature.clone(),
                data: field.data.clone(),
            })
            .collect();
        let profile_name = self.mods_profile_name().unwrap_or_default();
        let temp_dir = std::env::temp_dir().join(format!(
            "modsmith-gui-override-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let result = (|| -> Result<String, String> {
            std::fs::create_dir_all(&temp_dir).map_err(|error| error.to_string())?;
            let store = Store::open_default().map_err(|error| error.to_string())?;
            if dialog.append_to_base {
                let Some(base) = dialog.base.as_ref() else {
                    return Err("no active base plugin target".to_owned());
                };
                let base_path = store.mod_content_path(&base.mod_id, &base.plugin_name);
                if !base_path.is_file() {
                    return Err(format!(
                        "base plugin file '{}' not found in mod {} '{}'",
                        base.plugin_name, base.mod_id, base.mod_name
                    ));
                }
                let plugin_temp = temp_dir.join(&base.plugin_name);
                std::fs::copy(&base_path, &plugin_temp).map_err(|error| error.to_string())?;
                let report = plugin::append_record_override_plugin(
                    &plugin_temp,
                    Path::new(&dialog.source_plugin_path),
                    dialog.source_offset,
                    flags,
                    &fields,
                    Some("ModSmith"),
                )
                .map_err(|error| error.to_string())?;
                let bytes = std::fs::read(&plugin_temp).map_err(|error| error.to_string())?;
                let record = store
                    .write_mod_file(&base.mod_id, &base.plugin_name, &bytes)
                    .map_err(|error| error.to_string())?;
                let verb = if report.replaced {
                    "replaced"
                } else {
                    "appended"
                };
                return Ok(format!(
                    "{} record {} in base mod {} '{}' ({} byte(s), {} record(s), masters: {}); run Deploy + Sync Plugins, then F5 in Records",
                    verb,
                    dialog.record_key,
                    record.id,
                    record.name,
                    report.bytes,
                    report.total_records,
                    report.masters.join(", ")
                ));
            }
            let plugin_temp = temp_dir.join(&dialog.plugin_name);
            let report = plugin::write_record_override_plugin(
                Path::new(&dialog.source_plugin_path),
                dialog.source_offset,
                &plugin_temp,
                flags,
                &fields,
                Some("ModSmith"),
            )
            .map_err(|error| error.to_string())?;
            let zip_path = temp_dir.join("override.zip");
            let file = std::fs::File::create(&zip_path).map_err(|error| error.to_string())?;
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer
                .start_file(format!("Data/{}", dialog.plugin_name), options)
                .map_err(|error| error.to_string())?;
            let mut source =
                std::fs::File::open(&plugin_temp).map_err(|error| error.to_string())?;
            std::io::copy(&mut source, &mut writer).map_err(|error| error.to_string())?;
            writer.finish().map_err(|error| error.to_string())?;
            let mod_name = format!("Override {}", dialog.plugin_name);
            let outcome = store
                .add_archive(&zip_path, Some(&mod_name))
                .map_err(|error| error.to_string())?;
            let record = store
                .set_category(&outcome.record.id, Some("PATCHES"))
                .map_err(|error| error.to_string())?;
            let mut enabled_note = String::new();
            if !profile_name.is_empty() {
                store
                    .enable_mod_last(&profile_name, &record.id)
                    .map_err(|error| error.to_string())?;
                enabled_note = format!(", enabled last in '{profile_name}'");
            }
            Ok(format!(
                "created override mod {} '{}' ({} byte(s), {} field(s), masters: {}) in category PATCHES{}; run Deploy + Sync Plugins, then F5 in Records",
                record.id,
                record.name,
                report.bytes,
                report.field_count,
                report.masters.join(", "),
                enabled_note
            ))
        })();
        let _ = std::fs::remove_dir_all(&temp_dir);
        match result {
            Ok(message) => {
                self.override_dialog = None;
                self.refresh_mods();
                self.records_status = message.clone();
                self.mods_status = message;
            }
            Err(error) => {
                if let Some(dialog) = self.override_dialog.as_mut() {
                    dialog.message = format!("override save failed: {error}");
                }
            }
        }
    }

    fn handle_override_key(&mut self, key: &Key) {
        let Some(dialog) = self.override_dialog.as_ref() else {
            return;
        };
        if dialog.add_buffer.is_some() {
            match key {
                Key::Named(NamedKey::Escape) => {
                    if let Some(dialog) = self.override_dialog.as_mut() {
                        dialog.add_buffer = None;
                        dialog.message.clear();
                    }
                }
                Key::Named(NamedKey::Enter) => self.apply_override_add_field(),
                Key::Named(NamedKey::Backspace) => {
                    if let Some(dialog) = self.override_dialog.as_mut()
                        && let Some(buffer) = dialog.add_buffer.as_mut()
                    {
                        buffer.pop();
                    }
                }
                Key::Named(NamedKey::Space) => {
                    if let Some(dialog) = self.override_dialog.as_mut()
                        && let Some(buffer) = dialog.add_buffer.as_mut()
                    {
                        buffer.push(' ');
                    }
                }
                Key::Character(text)
                    if !self.modifiers.control_key()
                        && !self.modifiers.alt_key()
                        && !text.chars().any(char::is_control) =>
                {
                    if let Some(dialog) = self.override_dialog.as_mut()
                        && let Some(buffer) = dialog.add_buffer.as_mut()
                    {
                        buffer.push_str(text);
                    }
                }
                _ => {}
            }
            return;
        }
        if dialog.edit_buffer.is_some() {
            if matches!(key, Key::Named(NamedKey::Escape)) {
                if let Some(dialog) = self.override_dialog.as_mut() {
                    dialog.edit_buffer = None;
                    dialog.message.clear();
                }
                return;
            }
            if matches!(key, Key::Named(NamedKey::Enter)) {
                self.apply_override_edit();
                return;
            }
            if matches!(key, Key::Named(NamedKey::Backspace)) {
                if let Some(dialog) = self.override_dialog.as_mut()
                    && let Some(buffer) = dialog.edit_buffer.as_mut()
                {
                    buffer.pop();
                }
                return;
            }
            if let Key::Character(text) = key
                && !self.modifiers.control_key()
                && !text.chars().any(char::is_control)
                && let Some(dialog) = self.override_dialog.as_mut()
                && let Some(buffer) = dialog.edit_buffer.as_mut()
            {
                buffer.push_str(text);
            }
            return;
        }
        let ctrl = self.modifiers.control_key();
        if ctrl {
            match key {
                Key::Character(text) if text.eq_ignore_ascii_case("s") => {
                    self.save_override_dialog();
                }
                Key::Character(text) if text.eq_ignore_ascii_case("z") => {
                    if let Some(dialog) = self.override_dialog.as_mut() {
                        dialog.edit_buffer = None;
                        if self.modifiers.shift_key() {
                            if redo_override(dialog) {
                                dialog.message = "redo applied".to_owned();
                            } else {
                                dialog.message = "nothing to redo".to_owned();
                            }
                        } else if undo_override(dialog) {
                            dialog.message = "undo applied".to_owned();
                        } else {
                            dialog.message = "nothing to undo".to_owned();
                        }
                    }
                }
                Key::Character(text) if text.eq_ignore_ascii_case("y") => {
                    if let Some(dialog) = self.override_dialog.as_mut() {
                        dialog.edit_buffer = None;
                        if redo_override(dialog) {
                            dialog.message = "redo applied".to_owned();
                        } else {
                            dialog.message = "nothing to redo".to_owned();
                        }
                    }
                }
                Key::Character(text) if text.eq_ignore_ascii_case("q") => self.request_quit(),
                _ => {}
            }
            return;
        }
        if let Key::Character(text) = key
            && text.eq_ignore_ascii_case("a")
        {
            if let Some(dialog) = self.override_dialog.as_mut() {
                dialog.edit_buffer = None;
                dialog.add_buffer = Some(String::new());
                dialog.message.clear();
            }
            return;
        }
        let state_height = self.state.as_ref().map(|state| state.height).unwrap_or(700.0);
        let visible = override_visible_rows(state_height);
        let mut close = false;
        let mut edit = false;
        let mut toggle_target = false;
        let mut cycle_reference = false;
        let mut delete_field = false;
        let mut copy_reference = false;
        if let Some(dialog) = self.override_dialog.as_mut() {
            let rows = override_row_count(dialog);
            match key {
                Key::Named(NamedKey::Escape) => close = true,
                Key::Named(NamedKey::ArrowUp) => {
                    dialog.selected = dialog.selected.saturating_sub(1);
                }
                Key::Named(NamedKey::ArrowDown) => {
                    dialog.selected = (dialog.selected + 1).min(rows.saturating_sub(1));
                }
                Key::Named(NamedKey::Home) => dialog.selected = 0,
                Key::Named(NamedKey::End) => dialog.selected = rows.saturating_sub(1),
                Key::Named(NamedKey::Enter) => edit = true,
                Key::Named(NamedKey::Delete) => delete_field = true,
                Key::Character(text) if text == " " => edit = true,
                Key::Character(text) if text.eq_ignore_ascii_case("t") => {
                    toggle_target = true;
                }
                Key::Character(text) if text.eq_ignore_ascii_case("r") => {
                    cycle_reference = true;
                }
                Key::Character(text) if text.eq_ignore_ascii_case("c") => {
                    copy_reference = true;
                }
                _ => {}
            }
            if dialog.selected >= 2 {
                let field_selected = dialog.selected - 2;
                if field_selected < dialog.scroll {
                    dialog.scroll = field_selected;
                } else if field_selected >= dialog.scroll + visible {
                    dialog.scroll = field_selected + 1 - visible;
                }
                let max_scroll = dialog.field_rows.len().saturating_sub(visible);
                dialog.scroll = dialog.scroll.min(max_scroll);
            } else {
                dialog.scroll = 0;
            }
        }
        if close {
            self.override_dialog = None;
            self.records_status = "override dialog cancelled".to_owned();
        } else if edit {
            self.start_override_edit();
        } else if delete_field
            && let Some(dialog) = self.override_dialog.as_mut()
        {
            if dialog.selected >= 2 {
                let row_index = dialog.selected - 2;
                let snapshot = override_snapshot(dialog);
                match delete_override_field(dialog, row_index) {
                    Ok((message, new_index)) => {
                        push_override_undo(dialog, snapshot);
                        if dialog.field_rows.is_empty() {
                            dialog.selected = 1;
                            dialog.scroll = 0;
                        } else {
                            let clamped = new_index.min(dialog.field_rows.len() - 1);
                            dialog.selected = 2 + clamped;
                            dialog.scroll = dialog.scroll.min(clamped);
                        }
                        dialog.message = message;
                    }
                    Err(message) => dialog.message = message,
                }
            } else {
                dialog.message =
                    "select a field row (not target/flags) to delete it from the override copy"
                        .to_owned();
            }
        } else if toggle_target
            && let Some(dialog) = self.override_dialog.as_mut()
        {
            if let Some(base_plugin_name) = dialog.base.as_ref().map(|base| base.plugin_name.clone()) {
                let snapshot = override_snapshot(dialog);
                dialog.append_to_base = !dialog.append_to_base;
                dialog.plugin_name = if dialog.append_to_base {
                    base_plugin_name
                } else {
                    dialog.new_plugin_name.clone()
                };
                push_override_undo(dialog, snapshot);
                dialog.message.clear();
            } else {
                dialog.message =
                    "no base plugin active; press Ctrl+N in Records to create one".to_owned();
            }
        } else if cycle_reference
            && let Some(dialog) = self.override_dialog.as_mut()
        {
            if dialog.reference_locked {
                dialog.message = format!(
                    "reference is locked to master '{}' (not a base-game master)",
                    dialog.owner_name
                );
            } else {
                let mut candidates: Vec<(usize, String)> = dialog
                    .columns
                    .iter()
                    .filter(|column| !column.is_base_game)
                    .map(|column| (column.plugin_order, column.plugin_name.clone()))
                    .collect();
                candidates.sort_by_key(|(order, _)| *order);
                if candidates.len() < 2 {
                    dialog.message =
                        "only one non-base mod column; reference cannot change".to_owned();
                } else {
                    let current_order = dialog
                        .columns
                        .get(dialog.reference_col)
                        .map(|column| column.plugin_order);
                    let next = current_order
                        .and_then(|order| candidates.iter().position(|(item, _)| *item == order))
                        .map(|index| (index + 1) % candidates.len())
                        .unwrap_or(0);
                    let next_order = candidates[next].0;
                    let source_order = dialog
                        .columns
                        .get(dialog.source_col)
                        .map(|column| column.plugin_order)
                        .unwrap_or(dialog.source_plugin_order);
                    let (reference_col, source_col) =
                        reorder_compare_columns(&mut dialog.columns, next_order, source_order);
                    dialog.reference_col = reference_col;
                    dialog.source_col = source_col;
                    dialog.field_rows =
                        rebuild_compare_rows(&dialog.columns, reference_col, source_col);
                    dialog.selected = 0;
                    dialog.scroll = 0;
                    dialog.message = format!(
                        "reference column 1: {}",
                        dialog.columns[reference_col].plugin_name
                    );
                }
            }
        } else if copy_reference
            && let Some(dialog) = self.override_dialog.as_mut()
        {
            if dialog.selected >= 2 {
                let row_index = dialog.selected - 2;
                let snapshot = override_snapshot(dialog);
                match copy_reference_field_to_source(dialog, row_index) {
                    Ok((message, new_index)) => {
                        push_override_undo(dialog, snapshot);
                        let clamped = new_index.min(dialog.field_rows.len().saturating_sub(1));
                        dialog.selected = 2 + clamped;
                        dialog.scroll = dialog.scroll.min(clamped);
                        dialog.message = message;
                    }
                    Err(message) => dialog.message = message,
                }
            } else {
                dialog.message =
                    "select a field row to copy its value from the REF column".to_owned();
            }
        }
    }

    fn handle_override_click(&mut self, x: f32, y: f32, state: &WindowState) {
        let Some(dialog) = self.override_dialog.as_ref() else {
            return;
        };
        if dialog.edit_buffer.is_some() || dialog.add_buffer.is_some() {
            return;
        }
        let (px, py, pw, ph) = override_dialog_layout(state.width, state.height);
        let (sx, sy, sw, sh) = override_save_rect(px, py, pw, ph);
        if x >= sx && x <= sx + sw && y >= sy && y <= sy + sh {
            self.save_override_dialog();
            return;
        }
        let rows_top = py + OVERRIDE_TOP_ROWS_OFFSET;
        let fields_top = py + OVERRIDE_FIELDS_TOP_OFFSET;
        if x >= px + 8.0 && x <= px + pw - 8.0 {
            if y >= rows_top && y < rows_top + 40.0 {
                let row = ((y - rows_top) / 20.0).floor() as usize;
                if row < 2
                    && let Some(dialog) = self.override_dialog.as_mut()
                {
                    dialog.selected = row;
                    dialog.scroll = 0;
                    dialog.message.clear();
                }
            } else if y >= fields_top && y < py + ph - 112.0 {
                let field_row =
                    dialog.scroll + ((y - fields_top) / 20.0).floor() as usize;
                if field_row < dialog.field_rows.len()
                    && let Some(dialog) = self.override_dialog.as_mut()
                {
                    dialog.selected = 2 + field_row;
                    dialog.message.clear();
                }
            }
        }
    }

    fn draw_override_dialog_ui(
        &self,
        ui: &mut UiBuilder,
        state: &WindowState,
        screen: (f32, f32),
    ) {
        let Some(dialog) = &self.override_dialog else {
            return;
        };
        // Dialog font floor: scales down to 0.82 stay >= 12 px.
        ui.font_scale = 1.24;
        let (x, y, width, height) = override_dialog_layout(state.width, state.height);
        ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
        ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
        ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
        let title = ui.fit_text(
            &format!(
                "{} - {} {}",
                if dialog.append_to_base {
                    "Append Record Override"
                } else {
                    "Create Record Override"
                },
                dialog.signature,
                dialog.record_key
            ),
            width - 76.0,
            1.35,
        );
        ui.text(&title, x + 16.0, y + 10.0, 1.35, [0.96, 0.96, 0.96], screen);
        let hint = ui.fit_text(
            "ENTER EDIT/COPY  C COPY-REF  A ADD  DEL REMOVE  R REF  T TARGET  CTRL+Z/Y  CTRL+S  ESC",
            width - 32.0,
            0.86,
        );
        ui.text(&hint, x + 16.0, y + 32.0, 0.86, [0.65, 0.72, 0.80], screen);
        let reference_name = dialog
            .columns
            .get(dialog.reference_col)
            .map(|column| column.plugin_name.as_str())
            .unwrap_or("-");
        let reference_note = if dialog.reference_locked {
            "master"
        } else {
            "column 1; R cycles mod"
        };
        let target_note = if dialog.append_to_base {
            dialog
                .base
                .as_ref()
                .map(|base| format!("appends to base '{}'", base.plugin_name))
                .unwrap_or_else(|| "appends to base".to_owned())
        } else {
            "new PATCHES mod".to_owned()
        };
        let source = format!(
            "edit source: #{} {} @ {} | ref: {} ({}) | {}",
            dialog.source_plugin_order + 1,
            dialog.source_plugin_name,
            dialog.source_offset,
            reference_name,
            reference_note,
            target_note
        );
        let source = ui.fit_text(&source, width - 32.0, 0.84);
        ui.text(&source, x + 16.0, y + 54.0, 0.84, [0.72, 0.80, 0.88], screen);
        ui.rect(x + 12.0, y + 72.0, width - 24.0, 1.0, [0.28, 0.33, 0.40], screen);
        let rows_top = y + OVERRIDE_TOP_ROWS_OFFSET;
        for row in 0..2usize {
            let row_y = rows_top + row as f32 * 20.0;
            let selected = row == dialog.selected;
            if selected {
                ui.rect(x + 8.0, row_y - 1.0, width - 16.0, 19.0, [0.20, 0.26, 0.34], screen);
            }
            let (label, value, _) = override_row_label(dialog, row);
            let label = ui.fit_text(&label, (width * 0.44).max(120.0), 0.88);
            ui.text(
                &label,
                x + 16.0,
                row_y + 2.0,
                0.88,
                if selected { [1.0, 0.94, 0.76] } else { [0.84, 0.88, 0.92] },
                screen,
            );
            let value = ui.fit_text(&value, (width * 0.52) - 24.0, 0.88);
            ui.text(
                &value,
                x + width - (width * 0.52),
                row_y + 2.0,
                0.88,
                if selected { [0.95, 0.98, 1.0] } else { [0.72, 0.80, 0.87] },
                screen,
            );
        }
        // xEdit-style side-by-side subrecord columns. Column 1 is the
        // reference (master, or selected mod when the master is base game).
        let table_x = x + 16.0;
        let table_w = width - 32.0;
        let label_w = (table_w * 0.18).clamp(76.0, 132.0);
        let col_count = dialog.columns.len().max(1) as f32;
        let col_w = ((table_w - label_w) / col_count).max(1.0);
        let table_header_y = rows_top + 44.0;
        let fields_top = y + OVERRIDE_FIELDS_TOP_OFFSET;
        ui.rect(
            table_x,
            table_header_y - 2.0,
            table_w,
            20.0,
            [0.085, 0.10, 0.13],
            screen,
        );
        ui.text(
            "FIELD",
            table_x + 2.0,
            table_header_y + 3.0,
            0.82,
            [0.72, 0.80, 0.88],
            screen,
        );
        for (column_index, column) in dialog.columns.iter().enumerate() {
            let cx = table_x + label_w + column_index as f32 * col_w;
            let is_reference = column_index == dialog.reference_col;
            let is_source = column_index == dialog.source_col;
            let background = if is_reference && is_source {
                [0.20, 0.30, 0.24]
            } else if is_reference {
                [0.15, 0.28, 0.20]
            } else if is_source {
                [0.16, 0.26, 0.38]
            } else {
                [0.12, 0.15, 0.19]
            };
            ui.rect(cx, table_header_y - 2.0, (col_w - 2.0).max(12.0), 20.0, background, screen);
            let prefix = match (is_reference, is_source) {
                (true, true) => "REF* ",
                (true, false) => "REF ",
                (false, true) => "EDIT* ",
                (false, false) => "",
            };
            let header = ui.fit_text(
                &format!("{prefix}{}", column.plugin_name),
                (col_w - 6.0).max(12.0),
                0.82,
            );
            ui.text(
                &header,
                cx + 2.0,
                table_header_y + 3.0,
                0.82,
                if is_reference || is_source {
                    [1.0, 0.95, 0.78]
                } else {
                    [0.72, 0.80, 0.86]
                },
                screen,
            );
        }
        let visible = override_visible_rows(state.height);
        let max_scroll = dialog.field_rows.len().saturating_sub(visible);
        let start = dialog.scroll.min(max_scroll);
        for line in 0..visible {
            let field_row_index = start + line;
            let Some(field_row) = dialog.field_rows.get(field_row_index) else {
                break;
            };
            let row_y = fields_top + line as f32 * 20.0;
            let selected = dialog.selected == 2 + field_row_index;
            if selected {
                ui.rect(table_x - 2.0, row_y - 1.0, table_w + 4.0, 19.0, [0.20, 0.26, 0.34], screen);
            }
            let label = ui.fit_text(&field_row.label, (label_w - 6.0).max(20.0), 0.82);
            ui.text(
                &label,
                table_x + 2.0,
                row_y + 2.0,
                0.82,
                if selected { [1.0, 0.94, 0.76] } else { [0.78, 0.84, 0.90] },
                screen,
            );
            let reference_cell = compare_cell_state(dialog, field_row, dialog.reference_col).0;
            for column_index in 0..dialog.columns.len() {
                let cx = table_x + label_w + column_index as f32 * col_w;
                let (cell, is_source, edited) =
                    compare_cell_state(dialog, field_row, column_index);
                let (text, color) = match cell {
                    None => ("—".to_owned(), [0.42, 0.48, 0.54]),
                    Some(data) => {
                        let same_reference =
                            reference_cell.as_ref().is_some_and(|reference| *reference == data);
                        let mut preview = compare_field_preview(&data);
                        if edited {
                            preview.push_str(" *");
                        }
                        let color = if is_source && edited {
                            [0.55, 0.95, 1.0]
                        } else if column_index == dialog.reference_col {
                            [0.74, 0.95, 0.78]
                        } else if same_reference {
                            [0.68, 0.76, 0.82]
                        } else {
                            [1.0, 0.76, 0.42]
                        };
                        (preview, color)
                    }
                };
                let preview = ui.fit_text(&text, (col_w - 6.0).max(12.0), 0.82);
                ui.text(&preview, cx + 2.0, row_y + 2.0, 0.82, color, screen);
            }
        }
        if !dialog.message.is_empty() {
            let message = ui.fit_text(&dialog.message, width - 32.0, 0.88);
            ui.text(&message, x + 16.0, y + height - 102.0, 0.88, [1.0, 0.62, 0.48], screen);
        }
        let (sx, sy, sw, sh) = override_save_rect(x, y, width, height);
        if let Some(buffer) = &dialog.add_buffer {
            ui.rect(x + 14.0, y + height - 76.0, width - 28.0, 26.0, [0.055, 0.07, 0.09], screen);
            let text = format!("Add subrecord SIG:HEXBYTES | SIG:hex:BYTES | SIG:text:VALUE: {buffer}_");
            let text = ui.fit_text(&text, width - 44.0, 0.88);
            ui.text(&text, x + 20.0, y + height - 70.0, 0.88, [1.0, 0.94, 0.78], screen);
            let hint = ui.fit_text(
                "ENTER add field to EDIT* override copy   ESC cancel add",
                width - 32.0,
                0.84,
            );
            ui.text(&hint, x + 16.0, y + height - 38.0, 0.84, [0.65, 0.72, 0.80], screen);
        } else if let Some(buffer) = &dialog.edit_buffer {
            ui.rect(x + 14.0, y + height - 76.0, width - 28.0, 26.0, [0.055, 0.07, 0.09], screen);
            let label = match dialog.selected {
                0 => "Plugin file".to_owned(),
                1 => "Flags (hex)".to_owned(),
                row => dialog
                    .field_rows
                    .get(row - 2)
                    .and_then(|field_row| {
                        field_row.source_field.and_then(|index| {
                            dialog.fields.get(index).map(|field| {
                                format!(
                                    "{} ({})",
                                    field.signature,
                                    if field.text_mode { "text" } else { "hex bytes" }
                                )
                            })
                        })
                    })
                    .unwrap_or_else(|| "Field".to_owned()),
            };
            let text = format!("{label}: {buffer}_");
            let text = ui.fit_text(&text, width - 44.0, 0.92);
            ui.text(&text, x + 20.0, y + height - 70.0, 0.92, [1.0, 0.94, 0.78], screen);
            let edit_hint = ui.fit_text(
                "ENTER apply edit   ESC cancel edit",
                width - 32.0,
                0.84,
            );
            ui.text(&edit_hint, x + 16.0, y + height - 38.0, 0.84, [0.65, 0.72, 0.80], screen);
        } else {
            let hovered = self.cursor.x as f32 >= sx
                && self.cursor.x as f32 <= sx + sw
                && self.cursor.y as f32 >= sy
                && self.cursor.y as f32 <= sy + sh;
            ui.rect(
                sx,
                sy,
                sw,
                sh,
                if hovered { [0.18, 0.38, 0.52] } else { [0.14, 0.30, 0.42] },
                screen,
            );
            ui.rect(sx, sy, 3.0, sh, [0.48, 0.76, 0.98], screen);
            let save_label = ui.fit_text(
                if dialog.append_to_base {
                    "APPEND TO BASE"
                } else {
                    "CREATE OVERRIDE"
                },
                sw - 16.0,
                0.92,
            );
            ui.text(&save_label, sx + 10.0, sy + 7.0, 0.92, [1.0, 0.96, 0.82], screen);
            let note = ui.fit_text(
                if dialog.append_to_base {
                    "appends/replaces 1 record in base; Enter edits or copies a missing field from REF; Del removes; R cycles reference (base-game master)"
                } else {
                    "writes 1 override from EDIT*; Enter edits/copies missing fields; Del removes; amber differs from REF; R cycles reference (base-game master)"
                },
                width - 190.0,
                0.82,
            );
            ui.text(&note, x + 16.0, y + height - 38.0, 0.82, [0.60, 0.68, 0.76], screen);
        }
        ui.font_scale = 1.0;
    }

    fn start_nexus_fetch(&mut self) {
        if self.nexus_busy {
            if let Some(dialog) = self.nexus_dialog.as_mut() {
                dialog.message = "Nexus request already running...".to_owned();
            }
            return;
        }
        let Some(raw) = self
            .nexus_dialog
            .as_ref()
            .map(|dialog| dialog.input.trim().to_owned())
        else {
            return;
        };
        if raw.starts_with("nxm://") {
            if let Some(dialog) = self.nexus_dialog.as_mut() {
                dialog.message =
                    "this is an nxm:// link; press Download (or Enter) to download it directly"
                        .to_owned();
            }
            return;
        }
        let Some((domain, mod_id, _file_hint)) = parse_nexus_mod_input(&raw) else {
            if let Some(dialog) = self.nexus_dialog.as_mut() {
                dialog.message =
                    "enter a Nexus mod URL (https://www.nexusmods.com/fallout4/mods/123) or domain:mod_id"
                        .to_owned();
            }
            return;
        };
        self.nexus_busy = true;
        let message = format!("fetching Nexus file list for {domain} mod {mod_id}...");
        if let Some(dialog) = self.nexus_dialog.as_mut() {
            dialog.message = message.clone();
        }
        self.mods_status = message;
        let slot = self.nexus_result.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<Vec<NexusFileCandidate>, String> {
                let client = NexusClient::from_config().map_err(|error| error.to_string())?;
                let files = client
                    .mod_files(&domain, mod_id)
                    .map_err(|error| error.to_string())?;
                Ok(files
                    .into_iter()
                    .map(|file| {
                        let name = if !file.name.trim().is_empty() {
                            file.name.trim().to_owned()
                        } else if !file.file_name.trim().is_empty() {
                            file.file_name.trim().to_owned()
                        } else {
                            format!("file {}", file.file_id)
                        };
                        let size = file
                            .size_kb
                            .map(|kb| {
                                if kb >= 1024 {
                                    format!("{:.1} MB", kb as f32 / 1024.0)
                                } else {
                                    format!("{kb} KB")
                                }
                            })
                            .or_else(|| {
                                file.size.map(|bytes| {
                                    format!("{:.1} MB", bytes as f32 / (1024.0 * 1024.0))
                                })
                            })
                            .unwrap_or_else(|| "?".to_owned());
                        NexusFileCandidate {
                            file_id: file.file_id,
                            label: format!(
                                "{}  {}  [{}] {}",
                                file.file_id,
                                name,
                                file.category_name.as_deref().unwrap_or("?"),
                                size
                            ),
                        }
                    })
                    .collect())
            })();
            let wrapped = result.map(NexusUiResult::Files);
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(wrapped);
            }
        });
    }

    fn start_nexus_download(&mut self) {
        if self.nexus_busy {
            if let Some(dialog) = self.nexus_dialog.as_mut() {
                dialog.message = "Nexus request already running...".to_owned();
            }
            return;
        }
        let Some(profile_name) = self.mods_profile_name() else {
            if let Some(dialog) = self.nexus_dialog.as_mut() {
                dialog.message = "no profile selected".to_owned();
            }
            return;
        };
        let Some(dialog) = self.nexus_dialog.as_ref() else {
            return;
        };
        let raw = dialog.input.trim().to_owned();
        let url = if raw.starts_with("nxm://") {
            raw
        } else if let Some((domain, mod_id, _)) = parse_nexus_mod_input(&raw) {
            let Some(file) = dialog.files.get(dialog.selected) else {
                if let Some(dialog) = self.nexus_dialog.as_mut() {
                    dialog.message =
                        "no file selected; press Fetch first (or paste an nxm:// link)".to_owned();
                }
                return;
            };
            format!("nxm://{domain}/mods/{mod_id}/files/{}", file.file_id)
        } else {
            if let Some(dialog) = self.nexus_dialog.as_mut() {
                dialog.message =
                    "paste an nxm:// link or Nexus mod URL with a selected file".to_owned();
            }
            return;
        };
        self.nexus_busy = true;
        let message = format!("downloading via Nexus for profile '{profile_name}'...");
        if let Some(dialog) = self.nexus_dialog.as_mut() {
            dialog.message = message.clone();
        }
        self.mods_status = message;
        let slot = self.nexus_result.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<String, String> {
                let store = Store::open_default().map_err(|error| error.to_string())?;
                let value = nxm::handle_nxm(&store, &url, Some(&profile_name))
                    .map_err(|error| error.to_string())?;
                if let Some(collection) = value.get("collection") {
                    let name = collection["name"].as_str().unwrap_or("collection");
                    let revision = collection["revision"].as_u64().unwrap_or(0);
                    let installed = collection["mods_installed"].as_u64().unwrap_or(0);
                    let errors = collection["errors"]
                        .as_array()
                        .map(|errors| errors.len())
                        .unwrap_or(0);
                    Ok(format!(
                        "Nexus collection '{}' r{} installed into '{}': {} mod(s) installed, {} error(s)",
                        name, revision, profile_name, installed, errors
                    ))
                } else if let Some(record) = value.get("mod") {
                    let name = record["name"].as_str().unwrap_or("mod");
                    let id = record["id"].as_str().unwrap_or("?");
                    let created = value["created"].as_bool().unwrap_or(false);
                    let file_name = value["download"]["file_name"]
                        .as_str()
                        .unwrap_or("download");
                    let bytes = value["download"]["bytes"].as_u64().unwrap_or(0);
                    let category = record["category"]
                        .as_str()
                        .or_else(|| record["nexus_category"].as_str());
                    let mut message = format!(
                        "Nexus {} mod '{}' ({}) from {} ({}), enabled in '{}'{}",
                        if created { "installed" } else { "existing" },
                        name,
                        id,
                        file_name,
                        format_bytes(bytes),
                        profile_name,
                        category
                            .map(|category| format!(", category {category}"))
                            .unwrap_or_default()
                    );
                    if value["fomod_hint"].as_str().is_some() {
                        message.push_str(
                            "; FOMOD default options used -- right-click > Configure FOMOD... to change",
                        );
                    }
                    Ok(message)
                } else {
                    Ok(format!("Nexus link handled for '{profile_name}'"))
                }
            })();
            let wrapped = result.map(NexusUiResult::Installed);
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(wrapped);
            }
        });
    }

    fn move_nexus_selection(&mut self, state: &WindowState, down: bool) {
        let layout = nexus_layout(state.width, state.height);
        let Some(dialog) = self.nexus_dialog.as_mut() else {
            return;
        };
        if dialog.files.is_empty() {
            return;
        }
        if down {
            dialog.selected = (dialog.selected + 1).min(dialog.files.len() - 1);
        } else {
            dialog.selected = dialog.selected.saturating_sub(1);
        }
        let visible = layout.max_rows.max(1);
        if dialog.selected < dialog.scroll {
            dialog.scroll = dialog.selected;
        } else if dialog.selected >= dialog.scroll + visible {
            dialog.scroll = dialog.selected + 1 - visible;
        }
        let max_scroll = dialog.files.len().saturating_sub(visible);
        dialog.scroll = dialog.scroll.min(max_scroll);
    }

    fn handle_nexus_click(&mut self, x: f32, y: f32, state: &WindowState) {
        let layout = nexus_layout(state.width, state.height);
        if hit_rect(x, y, layout.fetch) {
            self.start_nexus_fetch();
            return;
        }
        if hit_rect(x, y, layout.download) {
            self.start_nexus_download();
            return;
        }
        if hit_rect(x, y, layout.cancel) {
            self.nexus_dialog = None;
            self.mods_status = "Nexus download cancelled".to_owned();
            return;
        }
        if x < layout.x
            || x > layout.x + layout.width
            || y < layout.list_top
            || y > layout.list_top + layout.max_rows as f32 * layout.row_height
        {
            return;
        }
        let Some(dialog) = self.nexus_dialog.as_mut() else {
            return;
        };
        let max_scroll = dialog.files.len().saturating_sub(layout.max_rows);
        let start = dialog.scroll.min(max_scroll);
        let row = ((y - layout.list_top) / layout.row_height).floor() as usize;
        let index = start + row;
        if row < layout.max_rows && index < dialog.files.len() {
            dialog.selected = index;
            dialog.message.clear();
        }
    }

    fn game_manager_rows() -> Vec<GameManagerRow> {
        match games::game_registry() {
            Ok(entries) => entries
                .into_iter()
                .map(|entry| GameManagerRow {
                    id: entry.id,
                    name: entry.name,
                    managed: entry.managed,
                    deploy_supported: entry.deploy_supported,
                    configured_path: entry.configured_path,
                    install_dir: entry
                        .install
                        .as_ref()
                        .map(|install| install.install_dir.clone()),
                    install_source: entry
                        .install
                        .as_ref()
                        .map(|install| install.source.clone()),
                    prefix_dir: entry
                        .install
                        .as_ref()
                        .and_then(|install| install.prefix_dir.clone())
                        .or(entry.configured_prefix),
                })
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    fn reload_games_dialog(&mut self) {
        let rows = Self::game_manager_rows();
        if let Some(dialog) = self.games_dialog.as_mut() {
            let len = rows.len();
            dialog.rows = rows;
            if len > 0 {
                dialog.selected = dialog.selected.min(len - 1);
            } else {
                dialog.selected = 0;
            }
        }
    }

    fn set_games_message(&mut self, message: String) {
        self.status = message.clone();
        self.mods_status = message.clone();
        if let Some(dialog) = self.games_dialog.as_mut() {
            dialog.message = message;
        }
    }

    fn open_games_dialog(&mut self) {
        self.menu_open = false;
        self.profile_context = None;
        self.games_dialog = Some(GamesDialog {
            selected: 0,
            rows: Self::game_manager_rows(),
            message: "Up/Down selects a game; Enter/Space toggles managed; P sets an install path".to_owned(),
        });
    }

    fn toggle_selected_game_managed(&mut self) {
        let Some(row) = self
            .games_dialog
            .as_ref()
            .and_then(|dialog| dialog.rows.get(dialog.selected))
            .cloned()
        else {
            return;
        };
        let next = !row.managed;
        let message = match modsmith_core::config::set_game_managed(&row.id, next) {
            Ok(paths) => {
                self.game_paths = paths;
                if next {
                    format!("'{}' is now managed by ModSmith", row.name)
                } else {
                    format!(
                        "'{}' is no longer managed (auto-detection/deploy disabled; profiles kept)",
                        row.name
                    )
                }
            }
            Err(error) => format!("could not update game '{}': {error}", row.name),
        };
        self.reload_games_dialog();
        self.set_games_message(message);
    }

    fn open_selected_game_path_prompt(&mut self) {
        let Some(row) = self
            .games_dialog
            .as_ref()
            .and_then(|dialog| dialog.rows.get(dialog.selected))
            .cloned()
        else {
            return;
        };
        let (action, title) = match row.id.as_str() {
            "fo4" => (
                PromptAction::SetFo4GamePath,
                "Fallout 4 install path".to_owned(),
            ),
            "cp2077" => (
                PromptAction::SetCp2077GamePath,
                "Cyberpunk 2077 install path".to_owned(),
            ),
            _ => (
                PromptAction::SetStarfieldGamePath,
                "Starfield install path".to_owned(),
            ),
        };
        self.prompt = Some(Prompt {
            title,
            hint: "Install dir (or Data dir); Enter saves and enables managing, empty Enter = auto-detect, Esc cancels".to_owned(),
            value: row.configured_path.unwrap_or_default(),
            action,
            secret: false,
        });
    }

    fn clear_selected_game_path(&mut self) {
        let Some(row) = self
            .games_dialog
            .as_ref()
            .and_then(|dialog| dialog.rows.get(dialog.selected))
            .cloned()
        else {
            return;
        };
        let message = match modsmith_core::config::set_game_install_dir(&row.id, None) {
            Ok(paths) => {
                self.game_paths = paths;
                format!(
                    "manual install path cleared for '{}' (auto-detect remains active if managed)",
                    row.name
                )
            }
            Err(error) => format!("could not clear install path: {error}"),
        };
        self.reload_games_dialog();
        self.set_games_message(message);
    }

    fn apply_game_path_prompt(&mut self, game: &str, raw: &str) {
        let trimmed = raw.trim();
        let result = if trimmed.is_empty() {
            modsmith_core::config::set_game_install_dir(game, None)
        } else {
            let path = expand_path(trimmed);
            modsmith_core::config::set_game_install_dir(game, Some(&path))
        };
        match result {
            Ok(paths) => {
                self.game_paths = paths;
                let name = games::display_name(game);
                let message = if trimmed.is_empty() {
                    format!("{name} install path cleared (auto-detect)")
                } else {
                    format!("{name} install path saved and managed enabled")
                };
                self.reload_games_dialog();
                self.set_games_message(message);
            }
            Err(error) => {
                let message =
                    format!("{} install path error: {error}", games::display_name(game));
                if self.games_dialog.is_some() {
                    self.set_games_message(message);
                } else {
                    self.status = message;
                    if game == "fo4" {
                        self.settings_open = true;
                        self.settings_selected = ACTION_COUNT + 8;
                    }
                }
            }
        }
    }

    fn handle_games_dialog_click(
        &mut self,
        x: f32,
        y: f32,
        state_width: f32,
        state_height: f32,
    ) {
        let layout = games_dialog_layout(state_width, state_height);
        if x < layout.x
            || x > layout.x + layout.width
            || y < layout.y
            || y > layout.y + layout.height
        {
            return;
        }
        if hit_rect(x, y, layout.actions[0]) {
            self.toggle_selected_game_managed();
            return;
        }
        if hit_rect(x, y, layout.actions[1]) {
            self.open_selected_game_path_prompt();
            return;
        }
        if hit_rect(x, y, layout.actions[2]) {
            self.clear_selected_game_path();
            return;
        }
        if hit_rect(x, y, layout.actions[3]) {
            self.games_dialog = None;
            return;
        }
        if y >= layout.list_top && y < layout.list_top + layout.max_rows as f32 * layout.row_height {
            let row = ((y - layout.list_top) / layout.row_height).floor() as usize;
            if let Some(dialog) = self.games_dialog.as_mut()
                && row < dialog.rows.len()
            {
                dialog.selected = row;
                dialog.message = format!(
                    "selected '{}' ({})",
                    dialog.rows[row].name, dialog.rows[row].id
                );
            }
        }
    }

    fn open_collections_dialog(&mut self) {
        self.workspace = Workspace::Mods;
        self.menu_open = false;
        self.collections_open = true;
        self.collections_delete_confirm = None;
        self.collection_tools_dialog = None;
        self.collections_scroll = 0;
        self.collections_input_focus = true;
        self.collections_message.clear();
        self.refresh_collections_data();
    }

    fn open_collection_tools_dialog(&mut self) {
        let Some(profile) = self.mods_profile_name() else {
            self.collections_message = "no profile selected".to_owned();
            return;
        };
        let store = match Store::open_default() {
            Ok(store) => store,
            Err(error) => {
                self.collections_message = format!("store unavailable: {error}");
                return;
            }
        };
        match collections::list_collection_tools(&store, &profile, None) {
            Ok(report) => {
                if report.tools.is_empty() {
                    self.collections_message =
                        format!("collection '{}' defines no tools", report.name);
                    return;
                }
                let count = report.tools.len();
                let selected = report.tools.iter().position(|tool| tool.exists).unwrap_or(0);
                self.collection_tools_dialog = Some(CollectionToolsDialog {
                    profile,
                    tools: report.tools,
                    selected,
                    confirm: false,
                    busy: false,
                    message: format!(
                        "{count} tool(s) from '{}'; Up/Down select, Run... executes, Esc closes",
                        report.name
                    ),
                    warnings: report.warnings,
                });
                self.collections_message = "collection tools opened".to_owned();
            }
            Err(error) => {
                self.collections_message = format!("cannot list collection tools: {error}");
            }
        }
    }

    fn run_selected_collection_tool(&mut self) {
        let Some(dialog) = self.collection_tools_dialog.clone() else {
            return;
        };
        if dialog.busy {
            if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                dialog.message = "tool is still running; wait for it to finish".to_owned();
            }
            return;
        }
        let Some(tool) = dialog.tools.get(dialog.selected).cloned() else {
            if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                dialog.message = "no collection tool selected".to_owned();
            }
            return;
        };
        if !tool.exists {
            if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                dialog.confirm = false;
                dialog.message = format!("executable not found: {}", tool.resolved_exe);
            }
            return;
        }
        if !dialog.confirm {
            if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                dialog.confirm = true;
                dialog.message = format!(
                    "Run external tool '{}' [{}]? Press Enter/Run... again to execute; Esc cancels",
                    tool.name, tool.runner
                );
            }
            return;
        }
        let store = match Store::open_default() {
            Ok(store) => store,
            Err(error) => {
                if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                    dialog.confirm = false;
                    dialog.message = format!("store unavailable: {error}");
                }
                return;
            }
        };
        let profile = dialog.profile.clone();
        let tool_name = tool.name.clone();
        if tool.on_start.as_deref() == Some("close") {
            match collections::run_collection_tool(
                &store,
                &profile,
                &tool_name,
                collections::CollectionToolRunOptions {
                    dry_run: false,
                    yes: true,
                    wait: Some(false),
                    ..Default::default()
                },
            ) {
                Ok(report) => {
                    self.collection_tools_dialog = None;
                    self.collection_tool_hidden = false;
                    self.mods_status = collection_tool_run_message(&report);
                    self.quit_requested = true;
                }
                Err(error) => {
                    if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                        dialog.confirm = false;
                        dialog.message = format!("tool failed: {error}");
                    }
                }
            }
            return;
        }
        let hide = matches!(tool.on_start.as_deref(), Some("hide") | Some("hide_recover"));
        let wait = if hide { Some(true) } else { None };
        if let Some(dialog) = self.collection_tools_dialog.as_mut() {
            dialog.confirm = false;
            dialog.busy = true;
            dialog.message = format!("running '{}' [{}]...", tool.name, tool.runner);
        }
        self.mods_status = format!("running collection tool '{}'...", tool.name);
        let slot = self.collection_tool_result.clone();
        let thread_profile = profile.clone();
        let thread_tool = tool_name.clone();
        std::thread::spawn(move || {
            let outcome = (|| -> Result<String, String> {
                let store = Store::open_default().map_err(|e| e.to_string())?;
                let report = collections::run_collection_tool(
                    &store,
                    &thread_profile,
                    &thread_tool,
                    collections::CollectionToolRunOptions {
                        dry_run: false,
                        yes: true,
                        wait,
                        ..Default::default()
                    },
                )
                .map_err(|e| e.to_string())?;
                Ok(collection_tool_run_message(&report))
            })();
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(outcome);
            }
        });
        if hide {
            self.collection_tool_hidden = true;
            if let Some(state) = &self.state {
                state.window.set_visible(false);
            }
        }
    }

    fn poll_collection_tool_result(&mut self) {
        let result = self
            .collection_tool_result
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let Some(result) = result else {
            return;
        };
        if self.collection_tool_hidden {
            self.collection_tool_hidden = false;
            if let Some(state) = &self.state {
                state.window.set_visible(true);
                state.window.focus_window();
            }
        }
        let message = match result {
            Ok(message) => message,
            Err(error) => format!("tool failed: {error}"),
        };
        if let Some(dialog) = self.collection_tools_dialog.as_mut() {
            dialog.busy = false;
            dialog.confirm = false;
            dialog.message = message.clone();
        }
        self.mods_status = message;
    }

    fn handle_collection_tools_click(
        &mut self,
        x: f32,
        y: f32,
        state_width: f32,
        state_height: f32,
    ) {
        let layout = collection_tools_layout(state_width, state_height);
        if x < layout.x
            || x > layout.x + layout.width
            || y < layout.y
            || y > layout.y + layout.height
        {
            return;
        }
        if hit_rect(x, y, layout.run) {
            self.run_selected_collection_tool();
            return;
        }
        if hit_rect(x, y, layout.cancel) {
            let busy = self
                .collection_tools_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.busy);
            if busy {
                if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                    dialog.message = "tool is still running; wait for it to finish".to_owned();
                }
            } else {
                self.collection_tools_dialog = None;
            }
            return;
        }
        let Some(dialog) = self.collection_tools_dialog.as_ref() else {
            return;
        };
        if dialog.busy || y < layout.list_top {
            return;
        }
        let row = ((y - layout.list_top) / layout.row_height).floor() as usize;
        if row >= layout.max_rows {
            return;
        }
        let len = dialog.tools.len();
        let max_scroll = len.saturating_sub(layout.max_rows);
        let start = dialog
            .selected
            .saturating_sub(layout.max_rows / 2)
            .min(max_scroll);
        let index = start + row;
        if index < len
            && let Some(dialog) = self.collection_tools_dialog.as_mut()
        {
            dialog.selected = index;
            dialog.confirm = false;
            dialog.message = format!("selected '{}'", dialog.tools[index].name);
        }
    }

    fn collection_warning_lines(&self) -> Vec<String> {
        let Some(state) = &self.collections_state else {
            return Vec::new();
        };
        let mut lines: Vec<String> = Vec::new();
        for warning in &state.mod_rule_warnings {
            if !lines.iter().any(|existing| existing == warning) {
                lines.push(warning.clone());
            }
        }
        for conflict in &state.mod_rule_conflicts {
            let line = format!("conflict: {conflict}");
            if !lines.iter().any(|existing| existing.contains(conflict)) {
                lines.push(line);
            }
        }
        for warning in &state.plugin_rule_warnings {
            if !lines.iter().any(|existing| existing == warning) {
                lines.push(warning.clone());
            }
        }
        for warning in &state.load_order_warnings {
            if !lines.iter().any(|existing| existing == warning) {
                lines.push(warning.clone());
            }
        }
        lines
    }

    fn refresh_collections_data(&mut self) {
        let store = match Store::open_default() {
            Ok(store) => store,
            Err(error) => {
                self.collections_downloads.clear();
                self.collections_state = None;
                self.collections_selected_download = None;
                self.collections_message = format!("store unavailable: {error}");
                return;
            }
        };
        self.collections_downloads = download::list_downloads(&store).unwrap_or_default();
        self.collections_state = None;
        let mut state_error = None;
        if let Some(profile_name) = self.mods_profile_name() {
            match collections::load_collection_state(&store, &profile_name) {
                Ok(state) => self.collections_state = state,
                Err(error) => state_error = Some(format!("collection state error: {error}")),
            }
        }
        if self.collections_downloads.is_empty() {
            self.collections_selected_download = None;
        } else if let Some(index) = self.collections_selected_download {
            self.collections_selected_download =
                Some(index.min(self.collections_downloads.len() - 1));
        }
        self.mod_order_edges = self
            .collections_state
            .as_ref()
            .map(|state| {
                state
                    .mod_order_edges
                    .iter()
                    .map(|edge| (edge.before.clone(), edge.after.clone()))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(error) = state_error {
            self.collections_message = error;
        }
    }

    fn poll_collections_result(&mut self) {
        let result = self
            .collections_result
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(result) = result {
            self.collections_busy = false;
            self.refresh_mods();
            self.refresh_collections_data();
            let message = match result {
                Ok(message) => message,
                Err(error) => format!("collection task failed: {error}"),
            };
            self.mods_status = message.clone();
            self.collections_message = message;
        }
    }

    fn start_collection_preview(&mut self) {
        if self.collections_busy {
            self.collections_message =
                "wait for the current collection task to finish".to_owned();
            return;
        }
        let Some(slug) = collection_slug_from_input(&self.collections_slug) else {
            self.collections_message =
                "enter a collection slug or Nexus collection URL first".to_owned();
            return;
        };
        let Some(profile) = self.profiles.get(self.selected_profile).cloned() else {
            self.collections_message = "no profile selected".to_owned();
            return;
        };
        let domain = modsmith_core::games::nexus_domain(&profile.game).map(str::to_owned);
        let include_optional = self.collections_optional;
        self.collections_busy = true;
        self.collections_message = format!(
            "checking collection '{slug}' (dry-run, no downloads)..."
        );
        self.mods_status = self.collections_message.clone();
        let slot = self.collections_result.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<String, String> {
                let client = NexusClient::from_config().map_err(|error| error.to_string())?;
                let info = collections::inspect_collection(
                    &client,
                    &slug,
                    domain.as_deref(),
                    None,
                )
                .map_err(|error| error.to_string())?;
                let total = info.mod_files.len();
                let optional = info.mod_files.iter().filter(|file| file.optional).count();
                let required = total.saturating_sub(optional);
                let would_process = if include_optional { total } else { required };
                Ok(format!(
                    "check '{}' ({}) r{}: {} mod file(s) ({} required, {} optional); install would process {} mod(s){} into profile '{}' -- press Install to download",
                    info.collection.name,
                    info.collection.slug,
                    info.revision_number,
                    total,
                    required,
                    optional,
                    would_process,
                    if include_optional {
                        " (optional included)"
                    } else {
                        ""
                    },
                    profile.name
                ))
            })();
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(result);
            }
        });
    }

    fn start_collection_install(&mut self) {
        if self.collections_busy {
            self.collections_message =
                "already installing a collection... (downloads run in the background)".to_owned();
            return;
        }
        let Some(slug) = collection_slug_from_input(&self.collections_slug) else {
            self.collections_message =
                "enter a collection slug or Nexus collection URL first".to_owned();
            return;
        };
        let Some(profile_name) = self.mods_profile_name() else {
            self.collections_message = "no profile selected".to_owned();
            return;
        };
        let include_optional = self.collections_optional;
        self.collections_busy = true;
        self.collections_message = format!(
            "installing collection '{slug}' into profile '{profile_name}'... (downloads mods; GUI stays responsive)"
        );
        self.mods_status = self.collections_message.clone();
        let slot = self.collections_result.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<String, String> {
                let store = Store::open_default().map_err(|e| e.to_string())?;
                let client = NexusClient::from_config().map_err(|e| e.to_string())?;
                let report = collections::install_collection(
                    &store,
                    &client,
                    &slug,
                    None,
                    &profile_name,
                    false,
                    include_optional,
                    None,
                )
                .map_err(|e| e.to_string())?;
                let summary = format!(
                    "installed '{}' ({}) r{} into '{}': {} installed, {} reused, {} optional skipped, {} unsupported skipped, {} error(s)",
                    report.name,
                    report.slug,
                    report.revision,
                    report.profile,
                    report.mods_installed,
                    report.mods_reused,
                    report.mods_skipped_optional,
                    report.mods_skipped_unsupported,
                    report.errors.len()
                );
                let mut message = if let Some(first_error) = report.errors.first() {
                    // Put the error first so it remains visible in the single-line
                    // dialog message instead of being truncated at the end.
                    format!("ERROR: {first_error} | {summary}")
                } else {
                    summary
                };
                if !report.fomod_defaulted.is_empty() {
                    message.push_str(&format!(
                        "; {} FOMOD mod(s) used default options",
                        report.fomod_defaulted.len()
                    ));
                }
                if !report.ini_tweaks_applied.is_empty() {
                    let targets: Vec<String> = report
                        .ini_tweaks_applied
                        .iter()
                        .map(|applied| {
                            format!(
                                "{} ({} key(s))",
                                applied.target_file, applied.keys_set
                            )
                        })
                        .collect();
                    message.push_str(&format!(
                        "; {} collection setting file(s) applied: {}",
                        report.ini_tweaks_applied.len(),
                        targets.join(", ")
                    ));
                }
                if !report.ini_tweak_warnings.is_empty() {
                    message.push_str(&format!(
                        "; INI tweak warning(s): {}",
                        report.ini_tweak_warnings.join(" | ")
                    ));
                }
                if !report.mod_rules_applied.is_empty()
                    || !report.mod_rule_conflicts.is_empty()
                    || !report.mod_rule_warnings.is_empty()
                {
                    message.push_str(&format!(
                        "; modRules: {} applied, {} conflict(s), {} warning(s)",
                        report.mod_rules_applied.len(),
                        report.mod_rule_conflicts.len(),
                        report.mod_rule_warnings.len()
                    ));
                }
                for order in &report.file_load_orders {
                    message.push_str(&format!(
                        "; file load order '{}': {} entries{}",
                        order.id,
                        order.entries.len(),
                        if order.id == "cyberpunk2077-archive" {
                            " (modlist.txt on deploy)"
                        } else {
                            " (not applied)"
                        }
                    ));
                }
                if !report.collection_tools.is_empty() {
                    message.push_str(&format!(
                        "; {} collection tool(s) available (run explicitly via CLI collections tools/run-tool): {}",
                        report.collection_tools.len(),
                        report.collection_tools.join(", ")
                    ));
                }
                if !report.load_order_warnings.is_empty() {
                    message.push_str(&format!(
                        "; {} load-order warning(s): {}",
                        report.load_order_warnings.len(),
                        report.load_order_warnings.join(" | ")
                    ));
                }
                Ok(message)
            })();
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(result);
            }
        });
    }

    fn delete_download_confirmed(&mut self, path: &str) {
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            download::delete_download_file(&store, Path::new(path)).map_err(|e| e.to_string())?;
            let name = Path::new(path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(path);
            Ok(format!("deleted download {name}"))
        })();
        self.refresh_collections_data();
        self.collections_message = match result {
            Ok(message) => message,
            Err(error) => format!("delete download failed: {error}"),
        };
        self.mods_status = self.collections_message.clone();
    }

    fn handle_collections_click(
        &mut self,
        x: f32,
        y: f32,
        state_width: f32,
        state_height: f32,
    ) {
        if self.collections_delete_confirm.is_some() {
            return;
        }
        let layout = collections_layout(state_width, state_height, self.collection_warning_lines().len());
        if x < layout.x
            || x > layout.x + layout.width
            || y < layout.y
            || y > layout.y + layout.height
        {
            return;
        }
        if hit_rect(x, y, layout.field) {
            self.collections_input_focus = true;
            self.collections_message.clear();
            return;
        }
        if hit_rect(x, y, layout.install) {
            self.start_collection_install();
            return;
        }
        if hit_rect(x, y, layout.optional) {
            self.collections_optional = !self.collections_optional;
            return;
        }
        if hit_rect(x, y, layout.actions[0]) {
            self.start_collection_preview();
            return;
        }
        if hit_rect(x, y, layout.actions[3]) {
            self.refresh_mods();
            self.refresh_collections_data();
            self.collections_message = "downloads refreshed".to_owned();
            self.mods_status = self.collections_message.clone();
            return;
        }
        if hit_rect(x, y, layout.actions[4]) {
            self.collection_tools_dialog = None;
            self.open_collection_tools_dialog();
            return;
        }
        if hit_rect(x, y, layout.actions[1]) {
            if self.collections_busy {
                self.collections_message =
                    "wait for the collection task to finish".to_owned();
                return;
            }
            if let Some(index) = self.collections_selected_download
                && let Some(entry) = self.collections_downloads.get(index).cloned()
            {
                self.begin_install_mod_archive(Path::new(&entry.path));
                self.refresh_collections_data();
                self.collections_message = self.mods_status.clone();
            } else {
                self.collections_message = "select a download first".to_owned();
            }
            return;
        }
        if hit_rect(x, y, layout.actions[2]) {
            if self.collections_busy {
                self.collections_message =
                    "wait for the collection task to finish".to_owned();
                return;
            }
            if let Some(index) = self.collections_selected_download
                && let Some(entry) = self.collections_downloads.get(index)
            {
                self.collections_delete_confirm = Some(entry.path.clone());
            } else {
                self.collections_message = "select a download first".to_owned();
            }
            return;
        }
        if y >= layout.list_top {
            let row = ((y - layout.list_top) / layout.row_height).floor() as usize;
            let max_scroll = self
                .collections_downloads
                .len()
                .saturating_sub(layout.max_rows);
            let start = self.collections_scroll.min(max_scroll);
            let index = start + row;
            if row < layout.max_rows && index < self.collections_downloads.len() {
                self.collections_selected_download = Some(index);
            }
        }
    }

    fn open_fomod_dialog(&mut self, mod_id: &str) {
        self.workspace = Workspace::Mods;
        let record = match Store::open_default().and_then(|store| store.load_mod(mod_id)) {
            Ok(record) => record,
            Err(error) => {
                self.mods_status = format!("could not load mod {mod_id}: {error}");
                return;
            }
        };
        let Some(fomod) = record.fomod.as_ref() else {
            self.mods_status = format!("mod '{}' has no FOMOD installer", record.name);
            return;
        };
        let Some(config) = fomod.config.as_ref() else {
            self.mods_status = format!(
                "mod '{}' has no parsed FOMOD config (re-import the archive to configure it)",
                record.name
            );
            return;
        };
        let steps = config.steps.clone();
        let mut selected = Vec::with_capacity(steps.len());
        for step in &steps {
            let mut step_groups = Vec::with_capacity(step.groups.len());
            for group in &step.groups {
                let mut options = vec![false; group.options.len()];
                for (option_index, option) in group.options.iter().enumerate() {
                    options[option_index] = fomod.selected.iter().any(|choice| {
                        choice.step.eq_ignore_ascii_case(&step.name)
                            && choice.group.eq_ignore_ascii_case(&group.name)
                            && choice.option.eq_ignore_ascii_case(&option.name)
                    });
                }
                if !options.iter().any(|value| *value) && !options.is_empty() {
                    match group.kind.to_ascii_lowercase().as_str() {
                        "selectall" => options.fill(true),
                        "selectany" => {
                            for (option_index, option) in group.options.iter().enumerate() {
                                if option.default_type.as_deref().is_some_and(|kind| {
                                    kind.eq_ignore_ascii_case("Required")
                                        || kind.eq_ignore_ascii_case("Recommended")
                                }) {
                                    options[option_index] = true;
                                }
                            }
                        }
                        _ => options[0] = true,
                    }
                }
                step_groups.push(options);
            }
            selected.push(step_groups);
        }
        let total_options = steps
            .iter()
            .flat_map(|step| step.groups.iter())
            .map(|group| group.options.len())
            .sum::<usize>();
        self.fomod_dialog = Some(FomodDialog {
            mod_id: record.id.clone(),
            mod_name: record.name.clone(),
            module_name: fomod.module_name.clone(),
            steps,
            selected,
            cursor: 0,
            scroll: 0,
            message: String::new(),
        });
        self.menu_open = false;
        self.mods_status = format!(
            "FOMOD configure '{}' ({} option(s)): Up/Down select, Space toggle, Enter apply, Esc cancel",
            record.name, total_options
        );
    }

    fn toggle_fomod_cursor(&mut self) {
        let Some(dialog) = self.fomod_dialog.as_mut() else {
            return;
        };
        if fomod_dialog_options(dialog) == 0 {
            dialog.message = "this FOMOD config has no options; press Enter to apply defaults".to_owned();
            return;
        }
        dialog.message.clear();
        let cursor = dialog.cursor;
        fomod_toggle_selected(dialog, cursor);
    }

    fn move_fomod_cursor(&mut self, state: &WindowState, down: bool) {
        let layout = fomod_layout(state.width, state.height);
        let Some(dialog) = self.fomod_dialog.as_mut() else {
            return;
        };
        let total = fomod_dialog_options(dialog);
        if total == 0 {
            return;
        }
        if down {
            dialog.cursor = (dialog.cursor + 1).min(total - 1);
        } else {
            dialog.cursor = dialog.cursor.saturating_sub(1);
        }
        dialog.message.clear();
        let rows = fomod_rows(dialog);
        let cursor_row = rows
            .iter()
            .position(|row| matches!(row, FomodRow::Option { flat, .. } if *flat == dialog.cursor))
            .unwrap_or(0);
        if cursor_row < dialog.scroll {
            dialog.scroll = cursor_row;
        } else if cursor_row >= dialog.scroll + layout.max_rows {
            dialog.scroll = cursor_row + 1 - layout.max_rows;
        }
        let max_scroll = rows.len().saturating_sub(layout.max_rows);
        dialog.scroll = dialog.scroll.min(max_scroll);
    }

    fn handle_fomod_click(&mut self, x: f32, y: f32, state_width: f32, state_height: f32) {
        let layout = fomod_layout(state_width, state_height);
        if hit_rect(x, y, layout.apply) {
            self.apply_fomod_dialog();
            return;
        }
        if hit_rect(x, y, layout.cancel) {
            self.fomod_dialog = None;
            self.mods_status = "FOMOD configure cancelled".to_owned();
            return;
        }
        if x < layout.x
            || x > layout.x + layout.width
            || y < layout.list_top
            || y > layout.list_top + layout.max_rows as f32 * layout.row_height
        {
            return;
        }
        let Some(dialog) = self.fomod_dialog.as_ref() else {
            return;
        };
        let rows = fomod_rows(dialog);
        let max_scroll = rows.len().saturating_sub(layout.max_rows);
        let start = dialog.scroll.min(max_scroll);
        let row = ((y - layout.list_top) / layout.row_height).floor() as usize;
        let row_index = start + row;
        if let Some(FomodRow::Option { flat, .. }) = rows.get(row_index) {
            let flat = *flat;
            if let Some(dialog) = self.fomod_dialog.as_mut() {
                dialog.cursor = flat;
                dialog.message.clear();
                fomod_toggle_selected(dialog, flat);
            }
        }
    }

    fn apply_fomod_dialog(&mut self) {
        let Some(dialog) = self.fomod_dialog.as_ref() else {
            return;
        };
        let mod_id = dialog.mod_id.clone();
        let mut options = Vec::new();
        for (step_index, step) in dialog.steps.iter().enumerate() {
            let mut groups = Vec::new();
            for (group_index, group) in step.groups.iter().enumerate() {
                let mut choices = Vec::new();
                for (option_index, option) in group.options.iter().enumerate() {
                    let selected = dialog
                        .selected
                        .get(step_index)
                        .and_then(|groups| groups.get(group_index))
                        .and_then(|options| options.get(option_index))
                        .copied()
                        .unwrap_or(false);
                    if selected {
                        choices.push(serde_json::json!({
                            "name": option.name,
                            "idx": option_index,
                        }));
                    }
                }
                groups.push(serde_json::json!({
                    "name": group.name,
                    "choices": choices,
                }));
            }
            options.push(serde_json::json!({
                "name": step.name,
                "groups": groups,
            }));
        }
        let payload = serde_json::json!({ "type": "fomod", "options": options });
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|error| error.to_string())?;
            let record = store
                .configure_fomod(&mod_id, Some(&payload))
                .map_err(|error| error.to_string())?;
            let auto_note = record
                .fomod
                .as_ref()
                .filter(|fomod| fomod.auto_selected)
                .and_then(|fomod| fomod.reason.as_deref())
                .map(|reason| format!("; fallback defaults used: {reason}"))
                .unwrap_or_default();
            Ok(format!(
                "configured FOMOD '{}' ({}): {} file(s){}; deploy the profile to apply",
                record.name,
                record.id,
                record.files.len(),
                auto_note
            ))
        })();
        match result {
            Ok(message) => {
                self.fomod_dialog = None;
                self.refresh_mods();
                self.mods_status = message;
            }
            Err(error) => {
                let message = format!("FOMOD configure failed: {error}");
                if let Some(dialog) = self.fomod_dialog.as_mut() {
                    dialog.message = message.clone();
                }
                self.mods_status = message;
            }
        }
    }

    fn play_profile(&mut self, profile_name: &str) {
        if self.collections_busy {
            self.mods_status =
                "collection install is running in the background; wait before launching".to_owned();
            return;
        }
        if let Some(active) = &self.play_in_progress {
            self.mods_status = format!("already preparing/launching profile '{active}'...");
            return;
        }
        if let Some(index) = self
            .profiles
            .iter()
            .position(|profile| profile.name.eq_ignore_ascii_case(profile_name))
        {
            if self.selected_profile != index {
                self.selected_mod = None;
            }
            self.selected_profile = index;
            self.mod_scroll = 0;
            self.remember_selected_profile();
        }
        let name = profile_name.to_owned();
        self.play_in_progress = Some(name.clone());
        self.mods_status = format!(
            "deploying + syncing + launching profile '{name}'... (this can take a while)"
        );
        let slot = self.play_result.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<String, String> {
                let store = Store::open_default().map_err(|e| e.to_string())?;
                let report = modsmith_core::launch::play(
                    &store,
                    &name,
                    modsmith_core::launch::PlayOptions {
                        game_path: None,
                        prefix_path: None,
                        dry_run: false,
                    },
                )
                .map_err(|e| e.to_string())?;
                let mut message = format!(
                    "deployed{} and launched {} profile '{}' via {}",
                    if let Some(sync) = &report.plugins_sync {
                        format!(", synced {} plugin(s)", sync.managed.len())
                    } else {
                        String::new()
                    },
                    report.game,
                    report.profile,
                    report.launch.display
                );
                if report.launch.modded {
                    message.push_str(" (modded)");
                }
                if let Some(redmod) = &report.deploy.redmod_deploy
                    && redmod.attempted
                    && redmod.success
                {
                    message.push_str("; REDmod deploy done");
                }
                Ok(message)
            })();
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(result);
            }
        });
    }

    fn refresh_mods(&mut self) {
        self.nexus_key_set = nexus::read_api_key().is_ok();
        self.nexus_usage = nexus::load_nexus_usage().or_else(nexus::cached_nexus_usage);
        let first_load = !self.mods_loaded;
        match Store::open_default() {
            Ok(store) => {
                self.profiles = store.list_profiles().unwrap_or_default();
                self.mods = store.list_mods().unwrap_or_default();
                self.custom_categories = store.list_custom_categories().unwrap_or_default();
                if first_load {
                    if let Some(last) = self.settings.last_profile.as_deref()
                        && let Some(index) = self
                            .profiles
                            .iter()
                            .position(|profile| profile.name.eq_ignore_ascii_case(last))
                    {
                        self.selected_profile = index;
                    } else if let Some(index) = self
                        .profiles
                        .iter()
                        .enumerate()
                        .max_by_key(|(_, profile)| profile.mods.len())
                        .map(|(index, _)| index)
                    {
                        self.selected_profile = index;
                    }
                }
                if self.selected_profile >= self.profiles.len() {
                    self.selected_profile = 0;
                }
                if let Some(selected) = self.selected_mod.clone()
                    && !self
                        .mods
                        .iter()
                        .any(|record| record.id == selected && self.mod_record_matches_profile(record))
                {
                    self.selected_mod = None;
                }
                self.mods_loaded = true;
                self.mods_status = format!(
                    "{} profile(s), {} mod(s) loaded",
                    self.profiles.len(),
                    self.mods.len()
                );
            }
            Err(error) => {
                self.mods_loaded = true;
                self.mods_status = format!("store unavailable: {error}");
            }
        }
        self.refresh_mod_order_edges();
        self.enforce_workspace_for_profile();
    }

    fn refresh_mod_order_edges(&mut self) {
        self.mod_order_edges = self
            .mods_profile_name()
            .and_then(|profile| {
                Store::open_default()
                    .ok()
                    .and_then(|store| collections::load_mod_order_edges(&store, &profile).ok())
            })
            .unwrap_or_default();
    }

    fn category_collapsed(&self, category: &str) -> bool {
        self.settings
            .collapsed_categories
            .iter()
            .any(|value| value.eq_ignore_ascii_case(category))
    }

    fn toggle_category_collapsed(&mut self, category: &str) -> bool {
        if let Some(index) = self
            .settings
            .collapsed_categories
            .iter()
            .position(|value| value.eq_ignore_ascii_case(category))
        {
            self.settings.collapsed_categories.remove(index);
            self.save_settings();
            false
        } else {
            self.settings.collapsed_categories.push(category.to_owned());
            self.save_settings();
            true
        }
    }

    fn mod_record_matches_profile(&self, record: &ModRecord) -> bool {
        let Some(profile) = self.profiles.get(self.selected_profile) else {
            return true;
        };
        let Some(game) = modsmith_core::store::canonical_game(&profile.game) else {
            return true;
        };
        record
            .game
            .as_deref()
            .and_then(modsmith_core::store::canonical_game)
            .is_some_and(|mod_game| mod_game == game)
    }

    fn mod_matches_search(&self, record: &ModRecord) -> bool {
        let category = self.mod_category_label(record);
        mod_search_matches(
            &self.mod_search,
            &record.name,
            &record.id,
            category,
            record.nexus_category.as_deref().unwrap_or(""),
            record
                .nexus
                .as_ref()
                .and_then(|nexus| nexus.file_name.as_deref())
                .unwrap_or(""),
        )
    }

    fn mods_search_rect(&self, state_width: f32) -> (f32, f32, f32, f32) {
        let panel = self.mods_sidebar_width();
        let width = (state_width - panel - 32.0).clamp(140.0, 360.0);
        (panel + 16.0, SUBTITLE_Y - 2.0, width, 20.0)
    }

    fn update_mod_search_status(&mut self) {
        let query = self.mod_search.trim().to_owned();
        if query.is_empty() {
            self.mods_status =
                "search mods: type a name/id/category; Enter selects first match; Esc clears"
                    .to_owned();
            return;
        }
        let matches = self
            .mods_display_rows()
            .iter()
            .filter(|row| matches!(row, ModsRow::Mod { .. }))
            .count();
        self.mods_status = format!(
            "search '{}': {} match(es) -- Enter selects first, Esc clears",
            query, matches
        );
    }

    fn jump_to_first_search_match(&mut self, state: &WindowState) {
        let rows = self.mods_display_rows();
        let found = rows.iter().enumerate().find_map(|(index, row)| match row {
            ModsRow::Mod { record, .. } => Some((index, (**record).clone())),
            _ => None,
        });
        let Some((index, record)) = found else {
            self.mods_status = format!(
                "no mods match search '{}'",
                self.mod_search.trim()
            );
            return;
        };
        self.selected_mod = Some(record.id.clone());
        let visible = ((state.height - self.mods_list_top(state.width) - 34.0)
            / self.mod_row_height())
        .floor()
        .max(1.0) as usize;
        if index < self.mod_scroll {
            self.mod_scroll = index;
        } else if index >= self.mod_scroll + visible {
            self.mod_scroll = index + 1 - visible;
        }
        self.mods_status = format!(
            "selected search match '{}' ({})",
            record.name, record.id
        );
    }

    fn mods_display_rows(&self) -> Vec<ModsRow> {
        let searching = !self.mod_search.trim().is_empty();
        let profile = self.profiles.get(self.selected_profile);
        let enabled_ids: Vec<String> = profile.map(|profile| profile.mods.clone()).unwrap_or_default();
        let mut records: BTreeMap<String, ModRecord> = self
            .mods
            .iter()
            .filter(|record| self.mod_record_matches_profile(record))
            .filter(|record| self.mod_matches_search(record))
            .map(|record| (record.id.clone(), record.clone()))
            .collect();
        let game = profile
            .map(|profile| profile.game.as_str())
            .unwrap_or("fo4")
            .to_owned();
        let cp2077 = game.eq_ignore_ascii_case("cp2077");
        let ordered_ids = loadorder::sort_mod_ids_with_edges(
            &enabled_ids,
            |id| {
                if cp2077 {
                    None
                } else {
                    records.get(id).and_then(|record| record.category.clone())
                }
            },
            &self.mod_order_edges,
        );
        let mut enabled: Vec<(ModRecord, usize)> = Vec::new();
        let mut number = 0usize;
        for id in ordered_ids {
            if let Some(record) = records.remove(&id) {
                number += 1;
                enabled.push((record, number));
            }
        }
        let mut disabled: Vec<ModRecord> = records.into_values().collect();
        disabled.sort_by_key(|record| record.name.to_ascii_lowercase());
        let mut rows = Vec::new();
        if self.settings.mods_group_by_category {
            let category_names: Vec<String> = if cp2077 {
                let mut names = BTreeMap::new();
                for (record, _) in &enabled {
                    let label = loadorder::category_label_for_game(record.category.as_deref(), &game);
                    names.entry(label.to_ascii_lowercase()).or_insert_with(|| label.to_owned());
                }
                for record in &disabled {
                    let label = loadorder::category_label_for_game(record.category.as_deref(), &game);
                    names.entry(label.to_ascii_lowercase()).or_insert_with(|| label.to_owned());
                }
                names.into_values().collect()
            } else {
                let mut names = vec![loadorder::UNCATEGORIZED.to_owned()];
                names.extend(loadorder::DEFAULT_CATEGORIES.iter().map(|value| (*value).to_owned()));
                for custom in &self.custom_categories {
                    if !names
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(custom))
                    {
                        names.push(custom.clone());
                    }
                }
                names
            };
            for category in &category_names {
                let mut members: Vec<(ModRecord, bool, Option<usize>)> = Vec::new();
                for (record, load_number) in &enabled {
                    if loadorder::category_label_for_game(record.category.as_deref(), &game) == category {
                        members.push((record.clone(), true, Some(*load_number)));
                    }
                }
                for record in &disabled {
                    if loadorder::category_label_for_game(record.category.as_deref(), &game) == category {
                        members.push((record.clone(), false, None));
                    }
                }
                if members.is_empty() {
                    continue;
                }
                rows.push(ModsRow::Header {
                    category: category.clone(),
                    count: members.len(),
                });
                if !searching && self.category_collapsed(category) {
                    continue;
                }
                for (record, enabled, load_number) in members {
                    rows.push(ModsRow::Mod { record: Box::new(record), enabled, load_number });
                }
            }
        } else {
            for (record, load_number) in enabled {
                rows.push(ModsRow::Mod { record: Box::new(record), enabled: true, load_number: Some(load_number) });
            }
            if !disabled.is_empty() {
                rows.push(ModsRow::Header { category: "DISABLED".to_owned(), count: disabled.len() });
                if searching || !self.category_collapsed("DISABLED") {
                    for record in disabled {
                        rows.push(ModsRow::Mod { record: Box::new(record), enabled: false, load_number: None });
                    }
                }
            }
        }
        rows
    }

    fn ensure_profiles_loaded(&mut self) {
        let first_load = !self.mods_loaded;
        if let Ok(store) = Store::open_default()
            && let Ok(profiles) = store.list_profiles()
        {
            self.profiles = profiles;
            if first_load {
                if let Some(last) = self.settings.last_profile.as_deref()
                    && let Some(index) = self
                        .profiles
                        .iter()
                        .position(|profile| profile.name.eq_ignore_ascii_case(last))
                {
                    self.selected_profile = index;
                } else if let Some(index) = self
                    .profiles
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, profile)| profile.mods.len())
                    .map(|(index, _)| index)
                {
                    self.selected_profile = index;
                }
            }
            if self.selected_profile >= self.profiles.len() {
                self.selected_profile = 0;
            }
        }
        self.enforce_workspace_for_profile();
    }

    fn remember_selected_profile(&mut self) {
        if let Some(name) = self.mods_profile_name()
            && self.settings.last_profile.as_deref() != Some(name.as_str())
        {
            self.settings.last_profile = Some(name);
            self.save_settings();
        }
    }

    fn mods_profile_name(&self) -> Option<String> {
        self.profiles
            .get(self.selected_profile)
            .map(|profile| profile.name.clone())
    }

    fn mods_game(&self) -> &str {
        self.profiles
            .get(self.selected_profile)
            .map(|profile| profile.game.as_str())
            .unwrap_or("fo4")
    }

    fn mod_category_label<'a>(&self, record: &'a ModRecord) -> &'a str {
        loadorder::category_label_for_game(record.category.as_deref(), self.mods_game())
    }

    fn studio_tools_available(&self) -> bool {
        let game = self
            .profiles
            .get(self.selected_profile)
            .map(|profile| profile.game.as_str());
        studio_available_for_profile_game(game)
    }

    /// Hide Studio and Materials for profiles whose engine is not Fallout 4
    /// (Cyberpunk 2077, Starfield). Returns true when the workspace changed.
    fn enforce_workspace_for_profile(&mut self) -> bool {
        if self.studio_tools_available() || self.workspace == Workspace::Mods {
            return false;
        }
        self.workspace = Workspace::Mods;
        self.material_dialog = None;
        self.menu_open = false;
        let game = self
            .profiles
            .get(self.selected_profile)
            .map(|profile| profile.game.as_str())
            .unwrap_or("?");
        self.mods_status = format!(
            "Studio, Materials and Records are only available for Fallout 4 profiles (selected profile is '{game}')"
        );
        true
    }

    fn toggle_mod(&mut self, mod_id: &str) {
        let Some(profile_name) = self.mods_profile_name() else {
            self.mods_status = "no profile selected".to_owned();
            return;
        };
        let enabled = self
            .profiles
            .get(self.selected_profile)
            .is_some_and(|profile| profile.mods.iter().any(|id| id == mod_id));
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            if enabled {
                store
                    .disable_mod(&profile_name, mod_id)
                    .map_err(|e| e.to_string())?;
                let parked = deploy::deactivate_mod_dlls(&store, &profile_name, mod_id)
                    .map_err(|e| e.to_string())?;
                Ok(format!(
                    "disabled {mod_id} in '{profile_name}' ({} DLL(s) parked)",
                    parked.len()
                ))
            } else {
                store
                    .enable_mod(&profile_name, mod_id)
                    .map_err(|e| e.to_string())?;
                Ok(format!("enabled {mod_id} in '{profile_name}'"))
            }
        })();
        self.refresh_mods();
        self.mods_status = match result {
            Ok(message) => message,
            Err(error) => format!("toggle failed: {error}"),
        };
    }

    fn move_mod_in_display_order(&mut self, mod_id: &str, direction: i32) {
        let Some(profile_name) = self.mods_profile_name() else {
            self.mods_status = "no profile selected".to_owned();
            return;
        };
        let game = self.mods_game().to_owned();
        let cp2077 = game.eq_ignore_ascii_case("cp2077");
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            let mut profile = store.load_profile(&profile_name).map_err(|e| e.to_string())?;
            if !profile.mods.iter().any(|id| id == mod_id) {
                return Err("enable the mod first to change its load order".to_owned());
            }
            let records: BTreeMap<String, ModRecord> = store
                .list_mods()
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|record| (record.id.clone(), record))
                .collect();
            let category = records.get(mod_id).map(|record| {
                loadorder::category_label_for_game(record.category.as_deref(), &game).to_owned()
            });
            let edges = collections::load_mod_order_edges(&store, &profile_name)
                .map_err(|error| error.to_string())?;
            let ordered = loadorder::sort_mod_ids_with_edges(
                &profile.mods,
                |id| {
                    if cp2077 {
                        None
                    } else {
                        records.get(id).and_then(|record| record.category.clone())
                    }
                },
                &edges,
            );
            let same_category: Vec<String> = ordered
                .into_iter()
                .filter(|id| {
                    records
                        .get(id)
                        .map(|record| {
                            loadorder::category_label_for_game(record.category.as_deref(), &game)
                        })
                        .unwrap_or(loadorder::UNCATEGORIZED)
                        == category.as_deref().unwrap_or(loadorder::UNCATEGORIZED)
                })
                .collect();
            let Some(position) = same_category.iter().position(|id| id == mod_id) else {
                return Err("mod not found in displayed load order".to_owned());
            };
            let target = position as i32 + direction;
            if target < 0 || target as usize >= same_category.len() {
                return Err("already at the edge of its category".to_owned());
            }
            let neighbor = &same_category[target as usize];
            let a = profile.mods.iter().position(|id| id == mod_id).unwrap();
            let b = profile.mods.iter().position(|id| id == neighbor).unwrap();
            profile.mods.swap(a, b);
            store.save_profile(&profile).map_err(|e| e.to_string())?;
            Ok(format!(
                "moved {mod_id} {} in load order (within '{}')",
                if direction < 0 { "earlier" } else { "later" },
                category.unwrap_or_else(|| "UNCATEGORIZED".to_owned())
            ))
        })();
        self.refresh_mods();
        self.mods_status = match result {
            Ok(message) => message,
            Err(error) => format!("move failed: {error}"),
        };
    }

    fn finish_mod_drag(&mut self, state: &WindowState) {
        let Some(drag) = self.mod_drag.take() else {
            return;
        };
        if !drag.dragging {
            return;
        }
        let rows_list = self.mods_display_rows();
        let list_top = self.mods_list_top(state.width);
        let row_height = self.mod_row_height();
        let visible = ((state.height - list_top - 34.0) / row_height)
            .floor()
            .max(1.0) as usize;
        if drag.pointer_y < list_top
            || drag.pointer_y > list_top + visible as f32 * row_height
        {
            self.mods_status = format!(
                "drag of '{}' cancelled (dropped outside the load-order list)",
                drag.mod_name
            );
            return;
        }
        let row = ((drag.pointer_y - list_top) / row_height).floor() as usize;
        let index = self.mod_scroll + row;
        let target = match rows_list.get(index) {
            Some(ModsRow::Mod {
                record,
                enabled: true,
                ..
            }) if record.id != drag.mod_id
                && self.mod_category_label(record) == drag.category =>
            {
                let row_top = list_top + row as f32 * row_height;
                Some((
                    record.id.clone(),
                    record.name.clone(),
                    drag.pointer_y > row_top + row_height * 0.5,
                ))
            }
            _ => None,
        };
        let Some((target_id, target_name, after)) = target else {
            self.mods_status = format!(
                "drop '{}' on an enabled mod in '{}' to reorder load order",
                drag.mod_name, drag.category
            );
            return;
        };
        let Some(profile_name) = self.mods_profile_name() else {
            self.mods_status = "no profile selected".to_owned();
            return;
        };
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|error| error.to_string())?;
            let mut profile = store
                .load_profile(&profile_name)
                .map_err(|error| error.to_string())?;
            if !profile.mods.iter().any(|id| id == &drag.mod_id) {
                return Err("only enabled mods can be reordered".to_owned());
            }
            let records: BTreeMap<String, ModRecord> = store
                .list_mods()
                .map_err(|error| error.to_string())?
                .into_iter()
                .map(|record| (record.id.clone(), record))
                .collect();
            let cp2077 = profile.game.eq_ignore_ascii_case("cp2077");
            let game = profile.game.clone();
            let category_of = |id: &str| {
                if cp2077 {
                    None
                } else {
                    records.get(id).and_then(|record| record.category.clone())
                }
            };
            let edges = collections::load_mod_order_edges(&store, &profile_name)
                .map_err(|error| error.to_string())?;
            let ordered = loadorder::sort_mod_ids_with_edges(&profile.mods, category_of, &edges);
            let same_category: Vec<String> = ordered
                .into_iter()
                .filter(|id| {
                    records
                        .get(id)
                        .map(|record| {
                            loadorder::category_label_for_game(record.category.as_deref(), &game)
                        })
                        .unwrap_or(loadorder::UNCATEGORIZED)
                        == drag.category
                })
                .collect();
            let reordered =
                reorder_in_category(&same_category, &drag.mod_id, &target_id, after)
                    .ok_or_else(|| format!("could not find both mods in '{}'", drag.category))?;
            let mut iter = reordered.into_iter();
            for id in &mut profile.mods {
                let same = records
                    .get(id)
                    .map(|record| {
                        loadorder::category_label_for_game(record.category.as_deref(), &game)
                            == drag.category
                    })
                    .unwrap_or(false);
                if same && let Some(next) = iter.next() {
                    *id = next;
                }
            }
            store
                .save_profile(&profile)
                .map_err(|error| error.to_string())?;
            Ok(format!(
                "moved '{}' {} '{}' in load order ({})",
                drag.mod_name,
                if after { "after" } else { "before" },
                target_name,
                drag.category
            ))
        })();
        self.refresh_mods();
        self.mods_status = match result {
            Ok(message) => message,
            Err(error) => format!("reorder failed: {error}"),
        };
    }

    fn remove_mod_confirmed(&mut self, mod_id: &str) {
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            for profile in store.list_profiles().map_err(|e| e.to_string())? {
                if profile.mods.iter().any(|id| id == mod_id) {
                    return Err(format!(
                        "mod is enabled in profile '{}'; disable it and deploy that profile first",
                        profile.name
                    ));
                }
            }
            for manifest in deploy::list_manifests(&store).map_err(|e| e.to_string())? {
                if manifest.entries.iter().any(|entry| entry.mod_id == mod_id) {
                    return Err(format!(
                        "mod still has deployed files for profile '{}'; deploy/purge that profile first",
                        manifest.profile
                    ));
                }
            }
            let record = store.remove_mod(mod_id).map_err(|e| e.to_string())?;
            Ok(format!("removed mod {} '{}'", record.id, record.name))
        })();
        self.refresh_mods();
        self.mods_status = match result {
            Ok(message) => message,
            Err(error) => format!("remove failed: {error}"),
        };
    }

    fn open_export_profile_prompt(&mut self) {
        let profile = self
            .mods_profile_name()
            .unwrap_or_else(|| "profile".to_owned());
        let default = std::env::var("HOME")
            .map(|home| format!("{home}/{profile}-modsmith.zip"))
            .unwrap_or_else(|_| format!("{profile}-modsmith.zip"));
        self.prompt = Some(Prompt {
            title: "Export profile for Steam Deck".to_owned(),
            hint: "Writes a self-contained ModSmith archive with mods, profile order and collection state".to_owned(),
            value: default,
            action: PromptAction::ExportProfile,
            secret: false,
        });
        self.menu_open = false;
    }

    fn open_import_profile_prompt(&mut self) {
        let default = if let Ok(home) = std::env::var("HOME") {
            format!("{home}/Downloads/")
        } else {
            String::new()
        };
        self.prompt = Some(Prompt {
            title: "Import profile (ModSmith / MO2 / Vortex)".to_owned(),
            hint: "ModSmith archive .zip, or mo2:<instance>::<profile> or vortex:<state.json>::<profile>".to_owned(),
            value: default,
            action: PromptAction::ImportProfile,
            secret: false,
        });
        self.menu_open = false;
    }

    fn export_profile_to(&mut self, path: &Path, overwrite: bool) {
        let Some(profile_name) = self.mods_profile_name() else {
            self.mods_status = "no profile selected".to_owned();
            return;
        };
        let result = (|| -> Result<Option<String>, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            match portability::export_profile(&store, &profile_name, path, overwrite) {
                Ok(report) => Ok(Some(format!(
                    "exported profile '{}' to {}: {} mod(s), {} file(s), {:.1} MB{}",
                    report.profile,
                    report.archive,
                    report.mods,
                    report.files,
                    report.bytes as f64 / (1024.0 * 1024.0),
                    if report.collection {
                        format!(
                            ", collection '{}' ({})",
                            report.collection_name.as_deref().unwrap_or("?"),
                            report.collection_slug.as_deref().unwrap_or("?")
                        )
                    } else {
                        String::new()
                    }
                ))),
                Err(modsmith_core::error::Error::Conflict(message)) if !overwrite => {
                    self.mods_confirm = Some(ModsConfirm::ExportProfileOverwrite(
                        path.to_path_buf(),
                    ));
                    self.mods_status = format!("{message}; press Y/Enter to overwrite");
                    Ok(None)
                }
                Err(error) => Err(error.to_string()),
            }
        })();
        if let Ok(Some(message)) = result {
            self.mods_status = message;
        } else if let Err(error) = result {
            self.mods_status = format!("export failed: {error}");
        }
    }

    fn import_profile_from(&mut self, path: &Path, overwrite: bool) {
        let result = (|| -> Result<Option<String>, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            match portability::import_profile(
                &store,
                path,
                &ImportProfileOptions {
                    name: None,
                    overwrite,
                    dry_run: false,
                    apply_ini_tweaks: true,
                    prefix_path: None,
                },
            ) {
                Ok(report) => {
                    let mut message = format!(
                        "imported profile '{}' ({}): {} mod(s) ({} new, {} reused, {} overwritten){}",
                        report.profile,
                        report.game,
                        report.mods_total,
                        report.mods_imported,
                        report.mods_reused,
                        report.mods_overwritten,
                        if report.collection_restored { ", collection state restored" } else { "" }
                    );
                    if !report.ini_tweaks_applied.is_empty() {
                        message.push_str(&format!(
                            ", {} INI tweak file(s) applied",
                            report.ini_tweaks_applied.len()
                        ));
                    }
                    if !report.warnings.is_empty() {
                        message.push_str(&format!("; warning: {}", report.warnings.join(" | ")));
                    }
                    message.push_str(" -- run Deploy (and Sync Plugins for FO4)");
                    Ok(Some(message))
                }
                Err(modsmith_core::error::Error::Conflict(message)) if !overwrite => {
                    self.mods_confirm = Some(ModsConfirm::ImportProfileOverwrite(
                        path.to_path_buf(),
                    ));
                    self.mods_status = format!("{message}; press Y/Enter to overwrite");
                    Ok(None)
                }
                Err(error) => Err(error.to_string()),
            }
        })();
        self.refresh_mods();
        self.refresh_collections_data();
        if let Ok(Some(message)) = &result {
            let imported_name = message
                .strip_prefix("imported profile '")
                .and_then(|rest| rest.split('\'').next())
                .unwrap_or("")
                .to_owned();
            if let Some(index) = self
                .profiles
                .iter()
                .position(|profile| profile.name == imported_name)
            {
                self.selected_profile = index;
                self.selected_mod = None;
                self.mod_scroll = 0;
                self.remember_selected_profile();
            }
            self.mods_status = message.clone();
        } else if let Err(error) = result {
            self.mods_status = format!("import failed: {error}");
        }
    }

    fn select_profile_after_import(&mut self, imported_name: &str) {
        if let Some(index) = self
            .profiles
            .iter()
            .position(|profile| profile.name == imported_name)
        {
            self.selected_profile = index;
            self.selected_mod = None;
            self.mod_scroll = 0;
            self.remember_selected_profile();
        }
    }

    fn manager_import_message(report: &migration::ManagerImportReport) -> String {
        let mut message = format!(
            "imported {} profile '{}' into '{}' ({}): {} mod(s), {} enabled, {} new, {} reused, {} overwritten{}",
            report.source,
            report.source_profile,
            report.profile,
            report.game,
            report.mods_total,
            report.mods_enabled,
            report.mods_imported,
            report.mods_reused,
            report.mods_overwritten,
            if report.plugins_ordered > 0 {
                format!("; {} plugin(s) ordered", report.plugins_ordered)
            } else {
                String::new()
            }
        );
        if report.categories_assigned > 0 || report.categories_uncategorized > 0 {
            message.push_str(&format!(
                "; categories {} assigned/{} uncategorized",
                report.categories_assigned, report.categories_uncategorized
            ));
        }
        if !report.file_load_orders.is_empty() {
            message.push_str(&format!(
                "; file load order {}",
                report.file_load_orders.join(",")
            ));
        }
        if !report.warnings.is_empty() {
            message.push_str(&format!("; warning: {}", report.warnings.join(" | ")));
        }
        message.push_str(" -- run Deploy (and Sync Plugins for FO4)");
        message
    }

    fn import_mo2_from(&mut self, instance: &Path, source_profile: Option<&str>, overwrite: bool) {
        let result = (|| -> Result<Option<String>, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            match migration::import_mo2_profile(
                &store,
                instance,
                &ManagerImportOptions {
                    source_profile,
                    overwrite,
                    apply_ini_tweaks: true,
                    ..Default::default()
                },
            ) {
                Ok(report) => Ok(Some(Self::manager_import_message(&report))),
                Err(modsmith_core::error::Error::Conflict(message)) if !overwrite => {
                    self.mods_confirm = Some(ModsConfirm::ImportMo2Overwrite {
                        instance: instance.to_path_buf(),
                        profile: source_profile.map(str::to_owned),
                    });
                    self.mods_status = format!("{message}; press Y/Enter to overwrite");
                    Ok(None)
                }
                Err(error) => Err(error.to_string()),
            }
        })();
        self.refresh_mods();
        self.refresh_collections_data();
        match result {
            Ok(Some(message)) => {
                if let Some((_, target)) = message
                    .split_once("' into '")
                    .and_then(|(_, rest)| rest.split_once('\''))
                {
                    self.select_profile_after_import(target);
                }
                self.mods_status = message;
            }
            Err(error) => self.mods_status = format!("MO2 import failed: {error}"),
            Ok(None) => {}
        }
    }

    fn import_vortex_from(
        &mut self,
        state_path: &Path,
        source_profile: Option<&str>,
        overwrite: bool,
    ) {
        let result = (|| -> Result<Option<String>, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            match migration::import_vortex_profile(
                &store,
                state_path,
                &ManagerImportOptions {
                    source_profile,
                    overwrite,
                    apply_ini_tweaks: true,
                    ..Default::default()
                },
            ) {
                Ok(report) => Ok(Some(Self::manager_import_message(&report))),
                Err(modsmith_core::error::Error::Conflict(message)) if !overwrite => {
                    self.mods_confirm = Some(ModsConfirm::ImportVortexOverwrite {
                        state: state_path.to_path_buf(),
                        profile: source_profile.map(str::to_owned),
                    });
                    self.mods_status = format!("{message}; press Y/Enter to overwrite");
                    Ok(None)
                }
                Err(error) => Err(error.to_string()),
            }
        })();
        self.refresh_mods();
        self.refresh_collections_data();
        match result {
            Ok(Some(message)) => {
                if let Some((_, target)) = message
                    .split_once("' into '")
                    .and_then(|(_, rest)| rest.split_once('\''))
                {
                    self.select_profile_after_import(target);
                }
                self.mods_status = message;
            }
            Err(error) => self.mods_status = format!("Vortex import failed: {error}"),
            Ok(None) => {}
        }
    }

    fn deploy_profile(&mut self) {
        let Some(profile_name) = self.mods_profile_name() else {
            self.mods_status = "no profile selected".to_owned();
            return;
        };
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            let report = deploy::deploy(
                &store,
                &profile_name,
                deploy::DeployOptions {
                    game_path: None,
                    dry_run: false,
                    force: false,
                    yes: false,
                },
            )
            .map_err(|e| e.to_string())?;
            let redmod_note = report
                .redmod_deploy
                .as_ref()
                .map(|redmod| {
                    if redmod.success && redmod.attempted {
                        "; REDmod deploy done".to_owned()
                    } else if redmod.success {
                        redmod
                            .warnings
                            .first()
                            .map(|warning| format!("; {warning}"))
                            .unwrap_or_default()
                    } else {
                        format!("; REDmod deploy FAILED: {}", redmod.warnings.join("; "))
                    }
                })
                .unwrap_or_default();
            Ok(format!("deploy finished for '{profile_name}'{redmod_note}"))
        })();
        self.refresh_mods();
        self.mods_status = match result {
            Ok(message) => message,
            Err(error) => format!("deploy failed: {error}"),
        };
    }

    fn purge_profile(&mut self) {
        let Some(profile_name) = self.mods_profile_name() else {
            self.mods_status = "no profile selected".to_owned();
            return;
        };
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            deploy::purge(&store, &profile_name, false, true).map_err(|e| e.to_string())?;
            Ok(format!("purged deployed files for '{profile_name}'"))
        })();
        self.refresh_mods();
        self.mods_status = match result {
            Ok(message) => message,
            Err(error) => format!("purge failed: {error}"),
        };
    }

    fn sync_plugins_profile(&mut self) {
        let Some(profile_name) = self.mods_profile_name() else {
            self.mods_status = "no profile selected".to_owned();
            return;
        };
        let loot_enabled = self.settings.loot_sort;
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            let report = core_plugins::sync_plugins_with_options(
                &store,
                &profile_name,
                None,
                None,
                false,
                &core_plugins::PluginsSyncOptions {
                    loot: loot_enabled,
                    loot_masterlist: None,
                    loot_userlist: None,
                },
            )
            .map_err(|e| e.to_string())?;
            let mut message = format!(
                "plugins synced for '{profile_name}': {} managed plugin(s) -> {}",
                report.managed.len(),
                report.plugins_txt
            );
            if report.plugin_rules_applied > 0 || !report.plugin_rule_warnings.is_empty() {
                message.push_str(&format!(
                    "; {} plugin rule(s) applied, {} warning(s)",
                    report.plugin_rules_applied,
                    report.plugin_rule_warnings.len()
                ));
            }
            if let Some(loot) = &report.loot {
                if loot.applied {
                    message.push_str(&format!(
                        "; LOOT ordered plugins ({} moved, {} constraints, {} warning(s))",
                        loot.plugins_moved,
                        loot.constraints_applied,
                        loot.warnings.len()
                    ));
                } else if let Some(warning) = loot.warnings.first() {
                    message.push_str(&format!("; {warning}"));
                }
            }
            Ok(message)
        })();
        self.refresh_mods();
        self.mods_status = match result {
            Ok(message) => message,
            Err(error) => format!("plugins sync failed: {error}"),
        };
    }

    fn texture_resolver(&self, project_dir: &Path) -> Option<AssetResolver> {
        let mut dirs = self.args.texture_dirs.clone();
        let mut ancestor = project_dir.to_path_buf();
        for _ in 0..4 {
            dirs.push(ancestor.clone());
            let Some(parent) = ancestor.parent() else {
                break;
            };
            ancestor = parent.to_path_buf();
        }
        match AssetResolver::new(&dirs, &self.args.texture_ba2s) {
            Ok(resolver) => Some(resolver),
            Err(error) => {
                eprintln!("texture resolver: {error}");
                None
            }
        }
    }

    fn save_settings(&self) {
        if let Err(error) = self.settings.save(&self.settings_path) {
            eprintln!("settings save failed: {error}");
        }
    }

    fn open_prompt(&mut self, action: MenuAction) {
        self.workspace = Workspace::Studio;
        self.menu_open = false;
        self.settings_open = false;
        self.prompt = match action {
            MenuAction::Open => Some(Prompt {
                title: "Open project directory".to_owned(),
                hint: "Enter a BodySlide directory (optionally dir::set name)".to_owned(),
                value: self.project_dir.display().to_string(),
                action: PromptAction::OpenProject,
                secret: false,
            }),
            MenuAction::SaveProjectAs => {
                let default_dest = self
                    .project_dir
                    .with_file_name(format!(
                        "{}_copy",
                        self.project_dir
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("project")
                    ));
                Some(Prompt {
                    title: "Save project as directory".to_owned(),
                    hint: "Existing destination must be empty; edits are saved into the copy".to_owned(),
                    value: default_dest.display().to_string(),
                    action: PromptAction::SaveProjectAs,
                    secret: false,
                })
            }
            MenuAction::ExportNif => {
                let stem = self
                    .session
                    .set()
                    .name
                    .chars()
                    .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
                    .collect::<String>();
                Some(Prompt {
                    title: "Export current outfit NIF to file".to_owned(),
                    hint: "Writes the current morphed/edited NIF (preview mannequin is never exported)".to_owned(),
                    value: self.project_dir.join(format!("export_{stem}.nif")).display().to_string(),
                    action: PromptAction::ExportNif,
                    secret: false,
                })
            }
            MenuAction::SavePresetAs => Some(Prompt {
                title: "Save preset as name".to_owned(),
                hint: "Stored in <project>/SliderPresets/<name>.xml".to_owned(),
                value: self.args.preset_save_name.clone(),
                action: PromptAction::SavePresetAs,
                secret: false,
            }),
            _ => None,
        };
    }

    fn convert_source_data(&self) -> Result<ConvertSourceData, String> {
        let (session, preset_name) = if self.session.slider_count() > 0 {
            let name = self
                .preset_index
                .and_then(|index| self.presets.get(index))
                .map(|preset| preset.name.clone());
            (&self.session, name)
        } else if let Some(mannequin) = &self.mannequin
            && mannequin.session.slider_count() > 0
        {
            (&mannequin.session, mannequin.preset_name.clone())
        } else {
            return Err(
                "no source slider values: open a body/outfit project with sliders or load a mannequin body"
                    .to_owned(),
            );
        };
        let set = session.set().clone();
        let (big_values, small_values) = session.values_snapshot();
        let mut big = BTreeMap::new();
        let mut small = BTreeMap::new();
        for (index, slider) in set.sliders.iter().enumerate() {
            if let Some(value) = big_values.get(index) {
                big.insert(slider.name.clone(), *value);
            }
            if set.gen_weights
                && let Some(value) = small_values.get(index)
            {
                small.insert(slider.name.clone(), *value);
            }
        }
        let label = format!(
            "'{}' ({} slider value(s), {})",
            set.name,
            set.sliders.len(),
            preset_name
                .as_ref()
                .map(|name| format!("preset '{name}'"))
                .unwrap_or_else(|| "current sliders".to_owned())
        );
        Ok((set, big, small, label))
    }

    fn convert_target_dirs(&self, target_dir_text: &str) -> Vec<PathBuf> {
        let trimmed = target_dir_text.trim().trim_matches('"');
        if !trimmed.is_empty() {
            return vec![expand_path(trimmed)];
        }
        let mut dirs = vec![self.project_dir.clone()];
        if let Some(mannequin) = &self.mannequin {
            dirs.push(mannequin.session.base_dir().to_path_buf());
        }
        if let Some(dir) = &self.args.mannequin_dir {
            dirs.push(dir.clone());
        }
        let mut seen = std::collections::HashSet::new();
        dirs.retain(|dir| seen.insert(dir.to_string_lossy().to_ascii_lowercase()));
        dirs
    }

    fn discover_convert_target_sets(&self, target_dir_text: &str) -> Vec<(PathBuf, String)> {
        let mut seen = std::collections::HashSet::new();
        let mut out: Vec<(PathBuf, String)> = Vec::new();
        for dir in self.convert_target_dirs(target_dir_text) {
            let Ok(sets) = slider::load_slider_sets(&dir) else {
                continue;
            };
            for set in sets.values() {
                if seen.insert(set.name.to_ascii_lowercase()) {
                    out.push((dir.clone(), set.name.clone()));
                }
            }
        }
        out.sort_by(|a, b| {
            convert_target_set_rank(&a.1)
                .cmp(&convert_target_set_rank(&b.1))
                .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
        });
        out
    }

    fn find_convert_target_set(
        &self,
        target_dir_text: &str,
        target_name: &str,
    ) -> Option<(PathBuf, slider::SliderSet)> {
        for dir in self.convert_target_dirs(target_dir_text) {
            let Ok(sets) = slider::load_slider_sets(&dir) else {
                continue;
            };
            if let Some(set) = sets
                .into_values()
                .find(|set| set.name.eq_ignore_ascii_case(target_name))
            {
                return Some((dir, set));
            }
        }
        None
    }

    fn refresh_convert_dialog_preview(&mut self) {
        let Some(dialog) = self.convert_dialog.clone() else {
            return;
        };
        let source = self.convert_source_data();
        let candidates = self.discover_convert_target_sets(&dialog.target_dir);
        let names: Vec<String> = candidates
            .iter()
            .map(|(_, name)| name.clone())
            .collect();
        let chosen = candidates
            .iter()
            .find(|(_, name)| name.eq_ignore_ascii_case(&dialog.target_set))
            .cloned()
            .or_else(|| candidates.first().cloned());
        let mut plan = None;
        let mut preview_error = None;
        if let Ok((source_set, big, small, _)) = &source {
            if let Some((dir, target_name)) = &chosen {
                match slider::load_slider_sets(dir)
                    .ok()
                    .and_then(|sets| {
                        sets.into_values()
                            .find(|set| set.name.eq_ignore_ascii_case(target_name))
                    }) {
                    Some(target_set) => match modsmith_studio::convert::plan_conversion(
                        source_set,
                        big,
                        small,
                        &target_set,
                        &[],
                    ) {
                        Ok(value) => plan = Some(value),
                        Err(error) => preview_error = Some(error.to_string()),
                    },
                    None => {
                        preview_error = Some(format!("target set '{target_name}' not found"));
                    }
                }
            } else if candidates.is_empty() {
                preview_error = Some(
                    "no target body sets found: type a BodySlide project dir in field 0 and press Enter/F5"
                        .to_owned(),
                );
            }
        } else if let Err(error) = &source {
            preview_error = Some(error.clone());
        }
        if let Some(dialog) = self.convert_dialog.as_mut() {
            dialog.target_sets = names;
            if let Some((_, target_name)) = &chosen {
                dialog.target_set = target_name.clone();
            } else {
                dialog.target_set.clear();
            }
            if let Ok((_, _, _, label)) = &source {
                dialog.source_label = label.clone();
            }
            dialog.plan = plan;
            dialog.preview_error = preview_error;
        }
    }

    fn open_convert_dialog(&mut self) {
        self.workspace = Workspace::Studio;
        self.menu_open = false;
        self.settings_open = false;
        self.ensure_profiles_loaded();
        let source = match self.convert_source_data() {
            Ok(source) => source,
            Err(error) => {
                self.status = error;
                return;
            }
        };
        let candidates = self.discover_convert_target_sets("");
        let target = candidates
            .first()
            .map(|(_, name)| name.clone())
            .unwrap_or_default();
        let safe_target: String = target
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
            .collect();
        let default_mod = if target.is_empty() {
            "Converted Body".to_owned()
        } else {
            format!("{target} Converted")
        };
        let out_nif = self
            .project_dir
            .join(format!(
                "converted_{}.nif",
                if safe_target.is_empty() {
                    "body"
                } else {
                    safe_target.as_str()
                }
            ))
            .display()
            .to_string();
        let has_target = !target.is_empty();
        self.convert_dialog = Some(ConvertDialog {
            selected: 0,
            target_dir: String::new(),
            target_set: target,
            target_sets: candidates
                .iter()
                .map(|(_, name)| name.clone())
                .collect(),
            source_label: source.3,
            mode: 0,
            mod_name: default_mod,
            out_nif,
            profile: String::new(),
            bundle_textures: true,
            plan: None,
            preview_error: None,
            message: if has_target {
                String::new()
            } else {
                "no target body sets found: type a BodySlide project dir in field 0 and press Enter/F5"
                    .to_owned()
            },
        });
        self.refresh_convert_dialog_preview();
        self.status = if has_target {
            "convert to body: pick target set/action; Enter on field 0 refreshes sets; Esc cancels"
                .to_owned()
        } else {
            "convert to body: no target sets found; set a target BodySlide dir".to_owned()
        };
    }

    fn execute_convert_dialog(&mut self, state: &mut WindowState) {
        let Some(dialog) = self.convert_dialog.clone() else {
            return;
        };
        let target_name = dialog.target_set.trim().to_owned();
        if target_name.is_empty() {
            if let Some(dialog) = self.convert_dialog.as_mut() {
                dialog.message = "no target body set selected".to_owned();
            }
            return;
        }
        let Some((target_dir, target_set)) =
            self.find_convert_target_set(&dialog.target_dir, &target_name)
        else {
            if let Some(dialog) = self.convert_dialog.as_mut() {
                dialog.message = format!(
                    "target set '{target_name}' not found in the target dir/current project/mannequin dir"
                );
            }
            return;
        };
        if dialog.mode.min(1) == 1 {
            match self.apply_conform_to_body(state, &target_dir, &target_set) {
                Ok(message) => {
                    self.convert_dialog = None;
                    self.status = message;
                }
                Err(error) => {
                    if let Some(dialog) = self.convert_dialog.as_mut() {
                        dialog.message = error.clone();
                    }
                    self.status = error;
                }
            }
            return;
        }
        let source = match self.convert_source_data() {
            Ok(source) => source,
            Err(error) => {
                if let Some(dialog) = self.convert_dialog.as_mut() {
                    dialog.message = error;
                }
                return;
            }
        };
        let (source_set, source_big, source_small, _) = source;
        let plan = match modsmith_studio::convert::plan_conversion(
            &source_set,
            &source_big,
            &source_small,
            &target_set,
            &[],
        ) {
            Ok(plan) => plan,
            Err(error) => {
                if let Some(dialog) = self.convert_dialog.as_mut() {
                    dialog.message = error.to_string();
                }
                return;
            }
        };
        let mod_name = dialog.mod_name.trim().to_owned();
        let out_raw = dialog.out_nif.trim().to_owned();
        let profile_name = dialog.profile.trim().to_owned();
        if mod_name.is_empty() && out_raw.is_empty() {
            if let Some(dialog) = self.convert_dialog.as_mut() {
                dialog.message = "provide a mod name and/or an output NIF path".to_owned();
            }
            return;
        }
        if !profile_name.is_empty() && mod_name.is_empty() {
            if let Some(dialog) = self.convert_dialog.as_mut() {
                dialog.message =
                    "enabling a profile requires a mod name (packaged store mod)".to_owned();
            }
            return;
        }
        let bundle_textures = dialog.bundle_textures;
        let temp_dir = std::env::temp_dir().join(format!(
            "modsmith-gui-convert-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let result = (|| -> Result<(String, bool), String> {
            let mut notes = Vec::new();
            let mut installed_mod = false;
            if mod_name.is_empty() {
                let mut out_path = expand_path(&out_raw);
                if out_path.extension().is_none() {
                    out_path = out_path.with_extension("nif");
                }
                let report = modsmith_studio::convert::write_converted_nif(
                    &target_dir,
                    &target_set,
                    &plan,
                    &out_path,
                )
                .map_err(|error| error.to_string())?;
                notes.push(format!(
                    "wrote {} file(s) to {}",
                    report.written_files.len(),
                    out_path.display()
                ));
            } else {
                let staged_root = temp_dir.join("staged");
                std::fs::create_dir_all(&staged_root).map_err(|error| error.to_string())?;
                let report = modsmith_studio::convert::write_converted_data_files(
                    &target_dir,
                    &target_set,
                    &plan,
                    &staged_root,
                )
                .map_err(|error| error.to_string())?;
                if bundle_textures {
                    let mut search_dirs = self.args.texture_dirs.clone();
                    for base in [self.project_dir.clone(), target_dir.clone()] {
                        let mut ancestor = base;
                        for _ in 0..4 {
                            search_dirs.push(ancestor.clone());
                            let Some(parent) = ancestor.parent() else {
                                break;
                            };
                            ancestor = parent.to_path_buf();
                        }
                    }
                    let big_path = PathBuf::from(&report.big_nif);
                    modsmith_studio::assets::bundle_nif_textures(
                        &big_path,
                        &staged_root,
                        &search_dirs,
                        &self.args.texture_ba2s,
                    )
                    .map_err(|error| format!("texture bundling failed: {error}"))?;
                }
                let mut files = Vec::new();
                collect_files_recursive(&staged_root, &staged_root, &mut files);
                files.sort();
                if files.is_empty() {
                    return Err("nothing was built".to_owned());
                }
                let zip_path = temp_dir.join("converted.zip");
                let file = std::fs::File::create(&zip_path).map_err(|error| error.to_string())?;
                let mut writer = zip::ZipWriter::new(file);
                let options = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                for rel in &files {
                    writer
                        .start_file(format!("Data/{rel}"), options)
                        .map_err(|error| error.to_string())?;
                    let mut source =
                        std::fs::File::open(staged_root.join(rel)).map_err(|error| error.to_string())?;
                    std::io::copy(&mut source, &mut writer).map_err(|error| error.to_string())?;
                }
                writer.finish().map_err(|error| error.to_string())?;
                let store = Store::open_default().map_err(|error| error.to_string())?;
                let outcome = store
                    .add_archive(&zip_path, Some(&mod_name))
                    .map_err(|error| error.to_string())?;
                let record = store
                    .set_category(&outcome.record.id, Some("OUTFITS & APPEARANCE"))
                    .map_err(|error| error.to_string())?;
                let mut enabled_note = String::new();
                if !profile_name.is_empty() {
                    let profile = store
                        .load_profile(&profile_name)
                        .map_err(|error| error.to_string())?;
                    if !matches!(profile.game.as_str(), "fo4" | "cp2077") {
                        return Err(format!(
                            "profile '{}' has unsupported game '{}' for converted body install",
                            profile_name, profile.game
                        ));
                    }
                    store
                        .enable_mod(&profile_name, &record.id)
                        .map_err(|error| error.to_string())?;
                    enabled_note = format!(", enabled in profile '{profile_name}'");
                }
                installed_mod = true;
                notes.push(format!(
                    "installed mod {} '{}' ({} file(s)){}",
                    record.id,
                    record.name,
                    record.files.len(),
                    enabled_note
                ));
            }
            Ok((
                format!("{}; {}", plan.describe(), notes.join(", ")),
                installed_mod,
            ))
        })();
        let _ = std::fs::remove_dir_all(&temp_dir);
        match result {
            Ok((message, installed_mod)) => {
                self.convert_dialog = None;
                if installed_mod {
                    self.refresh_mods();
                }
                self.status = message;
            }
            Err(error) => {
                if let Some(dialog) = self.convert_dialog.as_mut() {
                    dialog.message = error.clone();
                }
                self.status = error;
            }
        }
    }

    fn open_build_dialog(&mut self) {
        self.workspace = Workspace::Studio;
        self.ensure_profiles_loaded();
        if self.session.set().shapes.is_empty() || !self.session.source_nif().is_file() {
            self.menu_open = false;
            self.status = "nothing to build yet: File > New + Import Clothing... first".to_owned();
            return;
        }
        let set_name = self.session.set().name.clone();
        self.build_dialog = Some(BuildDialog {
            selected: 0,
            mod_name: format!("{set_name} Studio Mod"),
            craft_name: set_name,
            first_person: String::new(),
            profile: String::new(),
            bundle_textures: true,
            message: String::new(),
        });
        self.menu_open = false;
    }

    fn new_outfit_project_dir(&self) -> PathBuf {
        let base = Store::open_default()
            .map(|store| store.root().join("studio"))
            .unwrap_or_else(|_| std::env::temp_dir().join("modsmith-studio"));
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        base.join(format!("new-outfit-{stamp}"))
    }

    fn new_empty_outfit(&mut self, state: &mut WindowState) {
        let project_dir = self.new_outfit_project_dir();
        self.project_dir = project_dir;
        self.args.dir = self.project_dir.clone();
        self.session = MorphSession::empty(&self.project_dir, "New Outfit");
        self.preset_index = None;
        let resolver = self.texture_resolver(&self.project_dir);
        let mut new_textures = Vec::new();
        let new_shape_textures = HashMap::new();
        let mut new_mannequin_textures = HashMap::new();
        if let Some(resolver) = &resolver
            && let Some(mannequin) = &self.mannequin
        {
            load_textures_from_nif(
                mannequin.session.source_nif(),
                resolver,
                &mut new_textures,
                &mut new_mannequin_textures,
            );
        }
        self.textures = new_textures;
        self.shape_textures = new_shape_textures;
        self.mannequin_textures = new_mannequin_textures;
        self.editor = None;
        self.paint_bone = 0;
        self.selected = 0;
        self.scroll = 0;
        self.edit_shape.clear();
        self.edit_tool = EditTool::Select;
        self.edit_selection.clear();
        self.edit_undo.clear();
        self.edit_redo.clear();
        self.selection_box = None;
        self.dragging_select = false;
        self.dragging_lasso = false;
        self.lasso_points.clear();
        self.dragging_brush_select = false;
        self.brush_select_subtract = false;
        self.selection_additive = false;
        self.selection_subtractive = false;
        self.dragging_edit = false;
        self.edit_dirty = false;
        self.edit_drag_offsets.clear();
        self.paint_mode = "add".to_owned();
        self.mode = Mode::Sliders;
        if let Some(mannequin) = &mut self.mannequin {
            mannequin
                .session
                .restore_values(&mannequin.preset_big, &mannequin.preset_small);
        }
        self.rebuild_gpu(state);
        let mannequin_note = if let Some(mannequin) = &self.mannequin {
            match &mannequin.preset_name {
                Some(name) => format!("mannequin preview visible (game preset: {name})"),
                None => "mannequin preview visible (body defaults; no matching game preset)"
                    .to_owned(),
            }
        } else {
            "no mannequin loaded (launch with --mannequin-set to preview a body)".to_owned()
        };
        self.menu_open = false;
        self.status = format!(
            "new empty outfit with {mannequin_note}; File > Import Clothing... (Ctrl+I) to add pieces"
        );
    }

    fn open_clothing_import_dialog(&mut self) {
        self.workspace = Workspace::Studio;
        self.menu_open = false;
        self.settings_open = false;
        self.import_dialog = Some(build_import_dialog());
        self.status =
            "import clothing: Up/Down select, type to filter, Enter imports, Esc cancels".to_owned();
    }

    fn move_import_selection(&mut self, state: &WindowState, down: bool) {
        let layout = import_layout(state.width, state.height);
        let Some(dialog) = self.import_dialog.as_mut() else {
            return;
        };
        if dialog.filtered.is_empty() {
            return;
        }
        if down {
            dialog.selected = (dialog.selected + 1).min(dialog.filtered.len() - 1);
        } else {
            dialog.selected = dialog.selected.saturating_sub(1);
        }
        let visible = layout.max_rows.max(1);
        if dialog.selected < dialog.scroll {
            dialog.scroll = dialog.selected;
        } else if dialog.selected >= dialog.scroll + visible {
            dialog.scroll = dialog.selected + 1 - visible;
        }
        let max_scroll = dialog.filtered.len().saturating_sub(visible);
        dialog.scroll = dialog.scroll.min(max_scroll);
    }

    fn handle_import_click(&mut self, x: f32, y: f32, state: &mut WindowState) {
        let layout = import_layout(state.width, state.height);
        if hit_rect(x, y, layout.import) {
            self.import_selected_from_dialog(state);
            return;
        }
        if hit_rect(x, y, layout.cancel) {
            self.import_dialog = None;
            self.status = "import cancelled".to_owned();
            return;
        }
        if x < layout.x
            || x > layout.x + layout.width
            || y < layout.list_top
            || y > layout.list_top + layout.max_rows as f32 * layout.row_height
        {
            return;
        }
        let Some(dialog) = self.import_dialog.as_mut() else {
            return;
        };
        let max_scroll = dialog.filtered.len().saturating_sub(layout.max_rows);
        let start = dialog.scroll.min(max_scroll);
        let row = ((y - layout.list_top) / layout.row_height).floor() as usize;
        let index = start + row;
        if row < layout.max_rows && index < dialog.filtered.len() {
            dialog.selected = index;
            dialog.message.clear();
        }
    }

    fn import_selected_from_dialog(&mut self, state: &mut WindowState) {
        let Some(dialog) = self.import_dialog.as_ref() else {
            return;
        };
        let raw_filter = dialog.filter.trim().trim_matches('"').to_owned();
        let direct_path = if raw_filter.is_empty() {
            None
        } else {
            let candidate = expand_path(&raw_filter);
            candidate.is_file().then_some(candidate)
        };
        let path = direct_path.or_else(|| {
            dialog
                .filtered
                .get(dialog.selected)
                .and_then(|index| dialog.candidates.get(*index))
                .map(|candidate| candidate.path.clone())
        });
        let Some(path) = path else {
            if let Some(dialog) = self.import_dialog.as_mut() {
                dialog.message = "no clothing piece selected".to_owned();
            }
            return;
        };
        match self.import_clothing_nif(state, &path.display().to_string()) {
            Ok(message) => {
                self.import_dialog = None;
                self.status = message;
            }
            Err(error) => {
                if let Some(dialog) = self.import_dialog.as_mut() {
                    dialog.message = error.clone();
                }
                self.status = error;
            }
        }
    }

    fn import_clothing_nif(
        &mut self,
        state: &mut WindowState,
        raw: &str,
    ) -> Result<String, String> {
        let path = expand_path(raw.trim().trim_matches('"'));
        if !path.is_file() {
            return Err(format!("clothing NIF not found: {}", path.display()));
        }
        if !path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("nif"))
        {
            return Err(format!("not a .nif file: {}", path.display()));
        }
        if self.edit_dirty {
            return Err(
                "save or discard the current unsaved mesh edits before importing clothing"
                    .to_owned(),
            );
        }
        let mut ancestor = path.parent().map(Path::to_path_buf);
        for _ in 0..4 {
            let Some(dir) = ancestor else {
                break;
            };
            if !self.args.texture_dirs.iter().any(|existing| existing == &dir) {
                self.args.texture_dirs.push(dir.clone());
            }
            ancestor = dir.parent().map(Path::to_path_buf);
        }
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("clothing.nif")
            .to_owned();
        let empty_outfit = self.session.set().shapes.is_empty()
            && self.session.base_meshes().is_empty();
        let set_name = self.session.set().name.clone();
        if empty_outfit {
            let dir = self.project_dir.clone();
            let report = modsmith_studio::import::create_static_project(&dir, "New Outfit", &path)
                .map_err(|error| error.to_string())?;
            self.open_project(state, dir, Some(&report.set_name));
            if !self.status.starts_with("opened ") {
                return Err(format!(
                    "imported shapes but opening the new project failed: {}",
                    self.status
                ));
            }
            let names = report.shape_names.join(", ");
            let message = format!(
                "imported {} clothing shape(s) from {file_name} into '{}': {names} (static outfit; TAB -> Edit mode)",
                report.shapes_added, report.set_name
            );
            self.status = message.clone();
            Ok(message)
        } else if self.session.set().sliders.is_empty() {
            let dir = self.project_dir.clone();
            let report = modsmith_studio::import::append_nif_to_project(&dir, &set_name, &path)
                .map_err(|error| error.to_string())?;
            self.open_project(state, dir, Some(&set_name));
            if !self.status.starts_with("opened ") {
                return Err(format!(
                    "appended shapes but reopening the project failed: {}",
                    self.status
                ));
            }
            let message = format!(
                "appended {} clothing shape(s) from {file_name} to '{set_name}' ({} total shapes) (static outfit; TAB -> Edit mode)",
                report.shapes_added, report.shapes_total
            );
            self.status = message.clone();
            Ok(message)
        } else {
            Err(
                "current project has BodySlide sliders; use File > New (empty mannequin) before importing clothing pieces from other mods"
                    .to_owned(),
            )
        }
    }

    fn preset_target_is_outfit(&self) -> bool {
        self.session.slider_count() > 0
    }

    fn open_set_dialog(&mut self) {
        self.workspace = Workspace::Studio;
        self.menu_open = false;
        self.settings_open = false;
        let sets = match slider::load_slider_sets(&self.project_dir) {
            Ok(sets) => sets,
            Err(error) => {
                self.status = format!("load body/set failed: {error}");
                return;
            }
        };
        let mut entries: Vec<SetEntry> = sets
            .values()
            .map(|set| SetEntry {
                name: set.name.clone(),
                folder: set.data_folder.clone(),
                shapes: set.shapes.len(),
                is_body: set_is_body(&set.name, &set.data_folder),
            })
            .collect();
        entries.sort_by_key(|entry| (!entry.is_body, entry.name.to_ascii_lowercase()));
        let order: Vec<usize> = (0..entries.len()).collect();
        let current = self.session.set().name.clone();
        // Open at the top so body sets are immediately visible. Only preselect
        // the current set when it is already a body set; when the user is on an
        // outfit, preselect the first body set instead of scrolling past them.
        let selected = entries
            .iter()
            .position(|entry| entry.is_body && entry.name.eq_ignore_ascii_case(&current))
            .unwrap_or(0);
        let scroll = 0;
        let message = if entries.is_empty() {
            format!(
                "no slider sets found in {}",
                self.project_dir.display()
            )
        } else {
            String::new()
        };
        let filtered = order.clone();
        self.set_dialog = Some(SetDialog {
            entries,
            order,
            filtered,
            selected,
            scroll,
            filter: String::new(),
            message,
        });
        self.status =
            "load body/set: Up/Down select, type to filter, Enter loads, Esc cancels".to_owned();
    }

    fn move_set_selection(&mut self, state: &WindowState, delta: i32) {
        let layout = preset_layout(state.width, state.height);
        let Some(dialog) = self.set_dialog.as_mut() else {
            return;
        };
        if dialog.filtered.is_empty() {
            return;
        }
        let last = dialog.filtered.len() - 1;
        dialog.selected = if delta.is_negative() {
            dialog.selected.saturating_sub(delta.unsigned_abs() as usize)
        } else {
            (dialog.selected + delta as usize).min(last)
        };
        let max_scroll = dialog.filtered.len().saturating_sub(layout.max_rows);
        if dialog.selected < dialog.scroll {
            dialog.scroll = dialog.selected;
        }
        if dialog.selected >= dialog.scroll + layout.max_rows {
            dialog.scroll = dialog.selected + 1 - layout.max_rows;
        }
        dialog.scroll = dialog.scroll.min(max_scroll);
    }

    fn load_selected_set(&mut self, state: &mut WindowState) {
        let Some(dialog) = self.set_dialog.as_ref() else {
            return;
        };
        let Some(index) = dialog.filtered.get(dialog.selected).copied() else {
            if let Some(dialog) = self.set_dialog.as_mut() {
                dialog.message = "no slider set selected".to_owned();
            }
            return;
        };
        let Some(entry) = dialog.entries.get(index).cloned() else {
            return;
        };
        let dir = self.project_dir.clone();
        self.open_project(state, dir, Some(&entry.name));
        if self.status.starts_with("opened ") {
            self.set_dialog = None;
            self.status = format!(
                "loaded {} '{}' ({} shape(s)) -- adjust sliders, BATCH BUILD... builds outfits, S saves preset",
                if entry.is_body { "body" } else { "set" },
                entry.name,
                entry.shapes
            );
        } else if let Some(dialog) = self.set_dialog.as_mut() {
            dialog.message = self.status.clone();
        }
    }

    fn handle_set_click(&mut self, x: f32, y: f32, state: &mut WindowState) {
        let layout = preset_layout(state.width, state.height);
        if hit_rect(x, y, layout.load) {
            self.load_selected_set(state);
            return;
        }
        if hit_rect(x, y, layout.cancel) {
            self.set_dialog = None;
            self.status = "load body/set cancelled".to_owned();
            return;
        }
        if x < layout.x
            || x > layout.x + layout.width
            || y < layout.list_top
            || y > layout.list_top + layout.max_rows as f32 * layout.row_height
        {
            return;
        }
        let Some(dialog) = self.set_dialog.as_mut() else {
            return;
        };
        let max_scroll = dialog.filtered.len().saturating_sub(layout.max_rows);
        let start = dialog.scroll.min(max_scroll);
        let row = ((y - layout.list_top) / layout.row_height).floor() as usize;
        let position = start + row;
        if row < layout.max_rows && position < dialog.filtered.len() {
            dialog.selected = position;
            dialog.message.clear();
        }
    }

    fn open_preset_dialog(&mut self) {
        self.workspace = Workspace::Studio;
        self.menu_open = false;
        self.settings_open = false;
        let target_outfit = self.preset_target_is_outfit();
        let target_set = if target_outfit {
            Some(self.session.set().name.clone())
        } else {
            self.mannequin
                .as_ref()
                .map(|mannequin| mannequin.session.set().name.clone())
        };
        let target_current = if target_outfit {
            self.preset_index
                .and_then(|index| self.presets.get(index))
                .map(|preset| preset.name.clone())
        } else {
            self.mannequin
                .as_ref()
                .and_then(|mannequin| mannequin.preset_name.clone())
        };
        let mut order: Vec<usize> = (0..self.presets.len()).collect();
        if let Some(set_name) = &target_set {
            let mannequin_set = if target_outfit {
                None
            } else {
                self.mannequin.as_ref().map(|mannequin| mannequin.session.set())
            };
            order.sort_by_key(|index| {
                let preset = &self.presets[*index];
                let set_match = preset.set.eq_ignore_ascii_case(set_name);
                if target_outfit {
                    !set_match
                } else {
                    let overlap = mannequin_set
                        .map(|set| preset_slider_overlap(preset, set))
                        .unwrap_or(0);
                    let compatible = (set_match && overlap > 0) || overlap >= 5;
                    !compatible
                }
            });
        }
        let selected = target_current
            .and_then(|name| {
                order
                    .iter()
                    .position(|index| self.presets[*index].name.eq_ignore_ascii_case(&name))
            })
            .unwrap_or(0);
        let message = if self.presets.is_empty() {
            "no presets found in the project/BodySlide directories".to_owned()
        } else if !target_outfit && self.mannequin.is_none() {
            "no mannequin loaded; load onto a project with sliders or start with --mannequin-set"
                .to_owned()
        } else {
            String::new()
        };
        let filtered = order.clone();
        self.preset_dialog = Some(PresetDialog {
            order,
            filtered,
            selected,
            scroll: 0,
            filter: String::new(),
            message,
        });
        self.status =
            "load preset: Up/Down select, type to filter, Enter loads, Esc cancels".to_owned();
    }

    fn move_preset_selection(&mut self, state: &WindowState, down: bool) {
        let layout = preset_layout(state.width, state.height);
        let Some(dialog) = self.preset_dialog.as_mut() else {
            return;
        };
        if dialog.filtered.is_empty() {
            return;
        }
        if down {
            dialog.selected = (dialog.selected + 1).min(dialog.filtered.len() - 1);
        } else {
            dialog.selected = dialog.selected.saturating_sub(1);
        }
        let visible = layout.max_rows.max(1);
        if dialog.selected < dialog.scroll {
            dialog.scroll = dialog.selected;
        } else if dialog.selected >= dialog.scroll + visible {
            dialog.scroll = dialog.selected + 1 - visible;
        }
        let max_scroll = dialog.filtered.len().saturating_sub(visible);
        dialog.scroll = dialog.scroll.min(max_scroll);
    }

    fn open_import_preset_prompt(&mut self) {
        self.preset_dialog = None;
        self.menu_open = false;
        self.settings_open = false;
        let default = if let Ok(home) = std::env::var("HOME") {
            format!("{home}/Downloads/")
        } else {
            String::new()
        };
        self.prompt = Some(Prompt {
            title: "Browse / import preset XML".to_owned(),
            hint: "Path to a BodySlide preset .xml (from a mod/Downloads); imported into SliderPresets"
                .to_owned(),
            value: default,
            action: PromptAction::ImportPreset,
            secret: false,
        });
        self.status = "browse for a preset .xml file; Enter imports it into this project".to_owned();
    }

    fn import_preset_file(
        &mut self,
        raw: &str,
        state: &mut WindowState,
    ) -> Result<String, String> {
        let path = expand_path(raw.trim().trim_matches('"'));
        if !path.is_file() {
            return Err(format!("preset file not found: {}", path.display()));
        }
        let text = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
        let presets = slider::parse_presets(&text).map_err(|error| error.to_string())?;
        if presets.is_empty() {
            return Err(format!(
                "preset file {} contains no <Preset> entries",
                path.display()
            ));
        }
        let dest_dir = self.project_dir.join("SliderPresets");
        std::fs::create_dir_all(&dest_dir).map_err(|error| error.to_string())?;
        let base_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Preset.xml");
        let existing_dest = dest_dir.join(base_name);
        let same_file = path
            .canonicalize()
            .ok()
            .zip(existing_dest.canonicalize().ok())
            .is_some_and(|(source, existing)| source == existing);
        let mut dest_note = String::new();
        if !same_file {
            let dest = unique_preset_destination(&dest_dir, base_name);
            std::fs::write(&dest, text.as_bytes()).map_err(|error| error.to_string())?;
            dest_note = format!(" -> {}", dest.display());
        }
        let mut loaded = slider::load_presets(&self.project_dir);
        merge_presets(&mut loaded, &self.startup_presets);
        merge_presets(&mut loaded, &self.presets);
        self.presets = loaded;
        let names: Vec<String> = presets.iter().map(|preset| preset.name.clone()).collect();
        let first_name = presets[0].name.clone();
        self.open_preset_dialog();
        let position = self.preset_dialog.as_ref().and_then(|dialog| {
            dialog.filtered.iter().position(|index| {
                self.presets
                    .get(*index)
                    .is_some_and(|preset| preset.name.eq_ignore_ascii_case(&first_name))
            })
        });
        if let Some(position) = position {
            let layout = preset_layout(state.width, state.height);
            if let Some(dialog) = self.preset_dialog.as_mut() {
                dialog.selected = position;
                let visible = layout.max_rows.max(1);
                if position >= visible {
                    dialog.scroll = position + 1 - visible;
                }
                dialog.message = format!(
                    "imported {} preset(s) from {}: {}; select and press Enter to load",
                    presets.len(),
                    base_name,
                    names.join(", ")
                );
            }
        }
        Ok(format!(
            "imported {} preset(s) from {}{} ({}); select and press Enter to load",
            presets.len(),
            base_name,
            dest_note,
            names.join(", ")
        ))
    }

    fn handle_preset_click(&mut self, x: f32, y: f32, state: &mut WindowState) {
        let layout = preset_layout(state.width, state.height);
        if hit_rect(x, y, layout.browse) {
            self.open_import_preset_prompt();
            return;
        }
        if hit_rect(x, y, layout.load) {
            self.load_selected_preset(state);
            return;
        }
        if hit_rect(x, y, layout.cancel) {
            self.preset_dialog = None;
            self.status = "load preset cancelled".to_owned();
            return;
        }
        if x < layout.x
            || x > layout.x + layout.width
            || y < layout.list_top
            || y > layout.list_top + layout.max_rows as f32 * layout.row_height
        {
            return;
        }
        let Some(dialog) = self.preset_dialog.as_mut() else {
            return;
        };
        let max_scroll = dialog.filtered.len().saturating_sub(layout.max_rows);
        let start = dialog.scroll.min(max_scroll);
        let row = ((y - layout.list_top) / layout.row_height).floor() as usize;
        let index = start + row;
        if row < layout.max_rows && index < dialog.filtered.len() {
            dialog.selected = index;
            dialog.message.clear();
        }
    }

    fn load_selected_preset(&mut self, state: &mut WindowState) {
        let Some(dialog) = self.preset_dialog.as_ref() else {
            return;
        };
        let Some(index) = dialog.filtered.get(dialog.selected).copied() else {
            if let Some(dialog) = self.preset_dialog.as_mut() {
                dialog.message = "no preset selected".to_owned();
            }
            return;
        };
        match self.apply_preset_index(state, index) {
            Ok(message) => {
                self.preset_dialog = None;
                self.status = message;
            }
            Err(error) => {
                if let Some(dialog) = self.preset_dialog.as_mut() {
                    dialog.message = error.clone();
                }
                self.status = error;
            }
        }
    }

    fn apply_preset_index(
        &mut self,
        state: &mut WindowState,
        index: usize,
    ) -> Result<String, String> {
        let Some(preset) = self.presets.get(index).cloned() else {
            return Err(format!("preset #{index} not found"));
        };
        if self.session.slider_count() > 0 {
            let gen_weights = self.session.set().gen_weights;
            self.push_history();
            self.session.reset_defaults();
            let mut applied = 0usize;
            let mut missing = 0usize;
            for (name, value, size) in &preset.values {
                if size.eq_ignore_ascii_case("small") {
                    if gen_weights {
                        if self.session.set_small_value_by_name(name, *value) {
                            applied += 1;
                        } else {
                            missing += 1;
                        }
                    }
                } else if self.session.set_value_by_name(name, *value) {
                    applied += 1;
                } else {
                    missing += 1;
                }
            }
            self.preset_index = Some(index);
            let set_match = preset
                .set
                .eq_ignore_ascii_case(&self.session.set().name);
            let message = format!(
                "loaded preset '{}' onto outfit '{}' ({} value(s) applied{}{})",
                preset.name,
                self.session.set().name,
                applied,
                if missing > 0 {
                    format!(", {missing} unknown skipped")
                } else {
                    String::new()
                },
                if set_match {
                    String::new()
                } else {
                    "; preset set differs".to_owned()
                }
            );
            self.apply_values_from_session(state);
            Ok(message)
        } else {
            let Some(mannequin) = self.mannequin.as_mut() else {
                return Err(
                    "no mannequin loaded and outfit has no sliders; start with --mannequin-set or open a BodySlide project"
                        .to_owned(),
                );
            };
            mannequin.session.reset_defaults();
            let gen_weights = mannequin.session.set().gen_weights;
            let mut applied = 0usize;
            let mut missing = 0usize;
            for (name, value, size) in &preset.values {
                if size.eq_ignore_ascii_case("small") {
                    if gen_weights {
                        if mannequin.session.set_small_value_by_name(name, *value) {
                            applied += 1;
                        } else {
                            missing += 1;
                        }
                    }
                } else if mannequin.session.set_value_by_name(name, *value) {
                    applied += 1;
                } else {
                    missing += 1;
                }
            }
            let (big, small) = mannequin.session.values_snapshot();
            mannequin.preset_name = Some(preset.name.clone());
            mannequin.preset_big = big;
            mannequin.preset_small = small;
            let set_match = preset
                .set
                .eq_ignore_ascii_case(&mannequin.session.set().name);
            let mannequin_name = mannequin.session.set().name.clone();
            let message = format!(
                "loaded preset '{}' onto mannequin '{}' ({} value(s) applied{}{})",
                preset.name,
                mannequin_name,
                applied,
                if missing > 0 {
                    format!(", {missing} unknown skipped")
                } else {
                    String::new()
                },
                if set_match {
                    String::new()
                } else {
                    "; preset set differs".to_owned()
                }
            );
            self.apply_values_from_session(state);
            Ok(message)
        }
    }

    fn trigger_menu_action(&mut self, action: MenuAction, state: &mut WindowState) {
        if !self.studio_tools_available() {
            self.menu_open = false;
            match action {
                MenuAction::Settings => {
                    self.settings_open = true;
                    self.settings_selected = 0;
                    self.capturing_binding = None;
                }
                MenuAction::Controls => {
                    self.controls_open = true;
                    self.controls_scroll = 0;
                }
                MenuAction::Quit => self.request_quit(),
                _ => {
                    let game = self
                        .profiles
                        .get(self.selected_profile)
                        .map(|profile| profile.game.as_str())
                        .unwrap_or("?");
                    self.mods_status = format!(
                        "Studio and Materials are only available for Fallout 4 profiles (selected profile is '{game}')"
                    );
                }
            }
            return;
        }
        match action {
            MenuAction::New => {
                self.workspace = Workspace::Studio;
                self.new_empty_outfit(state);
            }
            MenuAction::ImportClothing => self.open_clothing_import_dialog(),
            MenuAction::LoadPreset => self.open_preset_dialog(),
            MenuAction::Open | MenuAction::SaveProjectAs | MenuAction::ExportNif | MenuAction::SavePresetAs => {
                self.open_prompt(action);
            }
            MenuAction::BuildMod => self.open_build_dialog(),
            MenuAction::BatchBuild => self.open_batch_dialog(),
            MenuAction::ConvertToBody => self.open_convert_dialog(),
            MenuAction::MaterialSwap => {
                self.open_material_swap_dialog();
            }
            MenuAction::SaveProject => self.save_project(),
            MenuAction::SavePreset => self.save_preset(None),
            MenuAction::Conform => {
                self.workspace = Workspace::Studio;
                self.conform_to_mannequin(state);
            }
            MenuAction::Controls => {
                self.workspace = Workspace::Studio;
                self.controls_open = true;
                self.controls_scroll = 0;
            }
            MenuAction::Settings => {
                self.workspace = Workspace::Studio;
                self.settings_open = true;
                self.settings_selected = 0;
                self.capturing_binding = None;
            }
            MenuAction::Quit => self.request_quit(),
        }
    }

    fn begin_install_mod_archive(&mut self, path: &Path) {
        match modsmith_core::store::inspect_archive_layout(path) {
            Ok(report) if report.needs_choice && report.candidates.len() > 1 => {
                let selected = report
                    .candidates
                    .iter()
                    .position(|candidate| candidate.recommended)
                    .unwrap_or(0);
                let count = report.candidates.len();
                self.layout_dialog = Some(ArchiveLayoutDialog {
                    archive_path: path.to_path_buf(),
                    report,
                    selected,
                    scroll: 0,
                    message: String::new(),
                });
                self.mods_status = format!(
                    "choose the Data folder inside this archive ({count} candidates; Up/Down + Enter)"
                );
            }
            Ok(_) => match self.install_mod_archive_path(path, None) {
                Ok(message) => self.mods_status = message,
                Err(error) => self.mods_status = format!("install failed: {error}"),
            },
            Err(error) => {
                self.mods_status = format!("cannot inspect archive layout: {error}");
            }
        }
    }

    fn install_mod_archive_path(
        &mut self,
        path: &Path,
        data_root: Option<&str>,
    ) -> Result<String, String> {
        let profile_game = self
            .profiles
            .get(self.selected_profile)
            .and_then(|profile| modsmith_core::store::canonical_game(&profile.game).map(str::to_owned));
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            let outcome = store
                .add_archive_with_data_root(path, None, None, None, data_root)
                .map_err(|e| e.to_string())?;
            if outcome.record.game.is_none()
                && let Some(game) = profile_game.as_deref()
            {
                store
                    .set_mod_game(&outcome.record.id, game)
                    .map_err(|e| e.to_string())?;
            }
            let record = store
                .set_category(&outcome.record.id, outcome.record.category.as_deref())
                .unwrap_or(outcome.record.clone());
            let fomod_note = if outcome
                .record
                .fomod
                .as_ref()
                .is_some_and(|fomod| fomod.auto_selected)
            {
                " (FOMOD default options used)"
            } else {
                ""
            };
            let root_note = outcome
                .record
                .data_root
                .as_deref()
                .filter(|root| !root.is_empty())
                .map(|root| format!(", data root '{root}'"))
                .unwrap_or_default();
            Ok(format!(
                "{} mod {} '{}' ({} file(s){root_note}){fomod_note}",
                if outcome.created { "installed" } else { "existing" },
                record.id,
                record.name,
                record.files.len()
            ))
        })();
        self.refresh_mods();
        result
    }

    fn execute_layout_dialog(&mut self) {
        let Some(dialog) = self.layout_dialog.clone() else {
            return;
        };
        let Some(candidate) = dialog.report.candidates.get(dialog.selected) else {
            return;
        };
        let root = candidate.path.clone();
        match self.install_mod_archive_path(&dialog.archive_path, Some(&root)) {
            Ok(message) => {
                self.layout_dialog = None;
                self.mods_status = message;
            }
            Err(error) => {
                if let Some(dialog) = self.layout_dialog.as_mut() {
                    dialog.message = error;
                }
            }
        }
    }

    fn move_layout_selection(&mut self, down: bool) {
        let layout_height = self
            .state
            .as_ref()
            .map(|state| archive_layout_dialog_layout(state.width, state.height).max_rows)
            .unwrap_or(4);
        if let Some(dialog) = self.layout_dialog.as_mut() {
            let count = dialog.report.candidates.len();
            if count == 0 {
                return;
            }
            if down {
                dialog.selected = (dialog.selected + 1).min(count - 1);
            } else {
                dialog.selected = dialog.selected.saturating_sub(1);
            }
            if dialog.selected < dialog.scroll {
                dialog.scroll = dialog.selected;
            } else if dialog.selected >= dialog.scroll + layout_height {
                dialog.scroll = dialog.selected + 1 - layout_height;
            }
        }
    }

    fn handle_layout_dialog_click(
        &mut self,
        x: f32,
        y: f32,
        state_width: f32,
        state_height: f32,
    ) {
        let layout = archive_layout_dialog_layout(state_width, state_height);
        if hit_rect(x, y, layout.install) {
            self.execute_layout_dialog();
            return;
        }
        if hit_rect(x, y, layout.cancel) {
            self.layout_dialog = None;
            self.mods_status = "archive import cancelled".to_owned();
            return;
        }
        if y >= layout.list_top && y < layout.list_top + layout.max_rows as f32 * layout.row_height {
            let row = ((y - layout.list_top) / layout.row_height).floor() as usize;
            if let Some(dialog) = self.layout_dialog.as_mut() {
                let index = dialog.scroll + row;
                if index < dialog.report.candidates.len() {
                    dialog.selected = index;
                }
            }
        }
    }

    fn create_profile_from_prompt(&mut self, raw: &str) {
        let parts: Vec<&str> = raw.split_whitespace().collect();
        let Some(name) = parts.first().copied() else {
            self.mods_status = "profile name is empty".to_owned();
            return;
        };
        let raw_game = parts.get(1).copied().unwrap_or("fo4");
        let Some(game) = games::canonical_game(raw_game) else {
            self.mods_status = format!(
                "create profile failed: unknown game '{raw_game}' (use fo4, cp2077 or starfield)"
            );
            return;
        };
        if !games::is_managed(game) {
            self.mods_status = format!(
                "game '{}' is not managed; open Games (Settings or right-click a profile) and enable it first",
                games::display_name(game)
            );
            return;
        }
        let result = (|| -> Result<String, String> {
            let store = Store::open_default().map_err(|e| e.to_string())?;
            let profile = store
                .create_profile(name, game)
                .map_err(|e| e.to_string())?;
            Ok(format!(
                "created profile '{}' for {}",
                profile.name, profile.game
            ))
        })();
        self.refresh_mods();
        if result.is_ok()
            && let Some(index) = self
                .profiles
                .iter()
                .position(|profile| profile.name.eq_ignore_ascii_case(name))
        {
            self.selected_profile = index;
            self.selected_mod = None;
            self.mod_scroll = 0;
            self.remember_selected_profile();
        }
        self.mods_status = match result {
            Ok(message) => message,
            Err(error) => format!("create profile failed: {error}"),
        };
    }

    fn handle_prompt_key(&mut self, key: &Key, state: &mut WindowState) {
        match key {
            Key::Named(NamedKey::Escape) => {
                self.prompt = None;
                self.status = "cancelled".to_owned();
            }
            Key::Named(NamedKey::Enter) => self.execute_prompt(state),
            Key::Named(NamedKey::Backspace) => {
                if let Some(prompt) = &mut self.prompt {
                    prompt.value.pop();
                }
            }
            Key::Character(_) if self.modifiers.control_key() && key_is(key, "v") => {
                match read_clipboard_text() {
                    Ok(text) => {
                        if let Some(prompt) = &mut self.prompt {
                            prompt.value.push_str(text.trim());
                        }
                    }
                    Err(error) => self.status = error,
                }
            }
            Key::Named(NamedKey::Space) => {
                if let Some(prompt) = &mut self.prompt {
                    prompt.value.push(' ');
                }
            }
            Key::Character(text) if !self.modifiers.control_key() => {
                if let Some(prompt) = &mut self.prompt {
                    prompt.value.push_str(text);
                }
            }
            _ => {}
        }
    }

    fn execute_prompt(&mut self, state: &mut WindowState) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        let value = prompt.value.trim().to_owned();
        if value.is_empty()
            && !matches!(
                prompt.action,
                PromptAction::SetNexusKey
                    | PromptAction::SetFo4GamePath
                    | PromptAction::SetFo4PrefixPath
                    | PromptAction::SetFo4LaunchCommand
                    | PromptAction::SetCp2077GamePath
                    | PromptAction::SetStarfieldGamePath
                    | PromptAction::SetWorkbenchArmor
            )
        {
            self.status = "empty input".to_owned();
            return;
        }
        match prompt.action {
            PromptAction::OpenProject => {
                let (dir_raw, set_name) = match value.split_once("::") {
                    Some((dir, set)) => (dir.trim(), Some(set.trim().to_owned()).filter(|s| !s.is_empty())),
                    None => (value.as_str(), None),
                };
                let dir = expand_path(dir_raw);
                self.open_project(state, dir, set_name.as_deref());
            }
            PromptAction::SaveProjectAs => {
                let dest = expand_path(&value);
                self.save_project_as(state, dest);
            }
            PromptAction::ExportNif => self.export_nif(&value),
            PromptAction::SavePresetAs => self.save_preset(Some(&value)),
            PromptAction::ImportPreset => {
                match self.import_preset_file(&value, state) {
                    Ok(message) => self.status = message,
                    Err(error) => {
                        let message = format!("import preset failed: {error}");
                        self.open_preset_dialog();
                        if let Some(dialog) = self.preset_dialog.as_mut() {
                            dialog.message = message.clone();
                        }
                        self.status = message;
                    }
                }
            }
            PromptAction::InstallMod => self.begin_install_mod_archive(&expand_path(&value)),
            PromptAction::NewProfile => self.create_profile_from_prompt(&value),
            PromptAction::NewRecordsBase => self.create_empty_base_plugin(&value),
            PromptAction::ExportProfile => {
                let path = expand_path(&value);
                self.export_profile_to(&path, false);
            }
            PromptAction::SetWorkbenchArmor => self.set_workbench_armor_override(&value),
            PromptAction::ImportProfile => {
                if let Some(rest) = value.strip_prefix("mo2:") {
                    let (instance, profile) = match rest.split_once("::") {
                        Some((instance, profile)) => (
                            instance.trim(),
                            Some(profile.trim().to_owned()).filter(|p| !p.is_empty()),
                        ),
                        None => (rest.trim(), None),
                    };
                    let path = expand_path(instance);
                    self.import_mo2_from(&path, profile.as_deref(), false);
                } else if let Some(rest) = value.strip_prefix("vortex:") {
                    let (state, profile) = match rest.split_once("::") {
                        Some((state, profile)) => (
                            state.trim(),
                            Some(profile.trim().to_owned()).filter(|p| !p.is_empty()),
                        ),
                        None => (rest.trim(), None),
                    };
                    let path = expand_path(state);
                    self.import_vortex_from(&path, profile.as_deref(), false);
                } else {
                    let path = expand_path(&value);
                    self.import_profile_from(&path, false);
                }
            }
            PromptAction::SetFo4GamePath => self.apply_game_path_prompt("fo4", &value),
            PromptAction::SetCp2077GamePath => self.apply_game_path_prompt("cp2077", &value),
            PromptAction::SetStarfieldGamePath => self.apply_game_path_prompt("starfield", &value),
            PromptAction::NewCategory => self.create_custom_category_from_prompt(&value),
            PromptAction::RenameMod => self.rename_mod_from_prompt(&value),
            PromptAction::SetFo4PrefixPath => {
                if value.is_empty() {
                    self.game_paths.fo4_prefix_path = None;
                } else {
                    let path = expand_path(&value);
                    if !path.is_dir() {
                        self.status = format!(
                            "Proton/Wine prefix is not a directory: {}",
                            path.display()
                        );
                        self.settings_open = true;
                        self.settings_selected = ACTION_COUNT + 9;
                        return;
                    }
                    let absolute = std::fs::canonicalize(&path).unwrap_or(path);
                    self.game_paths.fo4_prefix_path = Some(absolute.display().to_string());
                }
                match modsmith_core::config::save_game_paths(&self.game_paths) {
                    Ok(()) => {
                        self.status = format!(
                            "Fallout 4 Proton/Wine prefix: {}",
                            self.game_paths
                                .fo4_prefix_path
                                .as_deref()
                                .unwrap_or("(auto-detect)")
                        );
                    }
                    Err(error) => self.status = format!("save game paths failed: {error}"),
                }
            }
            PromptAction::SetFo4LaunchCommand => {
                self.game_paths.fo4_launch_command = (!value.is_empty()).then(|| value.clone());
                match modsmith_core::config::save_game_paths(&self.game_paths) {
                    Ok(()) => {
                        self.status = format!(
                            "Fallout 4 launch command: {}",
                            self.game_paths
                                .fo4_launch_command
                                .as_deref()
                                .unwrap_or("(Steam default)")
                        );
                    }
                    Err(error) => self.status = format!("save game paths failed: {error}"),
                }
            }
            PromptAction::SetNexusKey => {
                if value.is_empty() {
                    match nexus::clear_api_key() {
                        Ok(existed) => {
                            self.nexus_key_set = false;
                            self.nexus_user = None;
                            self.status = if existed {
                                "Nexus API key removed".to_owned()
                            } else {
                                "no Nexus API key was stored".to_owned()
                            };
                        }
                        Err(error) => self.status = format!("remove API key failed: {error}"),
                    }
                } else {
                    match nexus::write_api_key(&value) {
                        Ok(path) => {
                            self.nexus_key_set = true;
                            let mut message =
                                format!("Nexus API key saved to {}", path.display());
                            match NexusClient::with_api_key(value.clone())
                                .and_then(|client| client.validate_user())
                            {
                                Ok(user) => {
                                    let name = user
                                        .name
                                        .clone()
                                        .unwrap_or_else(|| format!("user {}", user.user_id));
                                    self.nexus_user = Some(name.clone());
                                    message.push_str(&format!(
                                        "; validated as {name}{}",
                                        if user.is_premium { " (Premium)" } else { "" }
                                    ));
                                }
                                Err(error) => {
                                    message.push_str(&format!("; validation failed: {error}"));
                                }
                            }
                            self.nexus_usage = nexus::load_nexus_usage()
                                .or_else(nexus::cached_nexus_usage);
                            self.status = message;
                        }
                        Err(error) => self.status = format!("save API key failed: {error}"),
                    }
                }
            }
        }
    }

    fn save_preset(&mut self, name_override: Option<&str>) {
        let name = name_override
            .unwrap_or(&self.args.preset_save_name)
            .trim()
            .to_owned();
        if name.is_empty() {
            self.status = "preset name is empty".to_owned();
            return;
        }
        let (big_values, small_values) = self.session.values_snapshot();
        let set = self.session.set();
        let mut values = Vec::new();
        for (index, slider) in set.sliders.iter().enumerate() {
            if let Some(value) = big_values.get(index) {
                values.push((slider.name.clone(), *value, "big".to_owned()));
            }
            if set.gen_weights
                && let Some(value) = small_values.get(index)
            {
                values.push((slider.name.clone(), *value, "small".to_owned()));
            }
        }
        let preset = slider::Preset {
            name: name.clone(),
            set: set.name.clone(),
            values,
        };
        let path = slider::preset_save_path(&self.project_dir, &name);
        match slider::write_presets_file(&path, std::slice::from_ref(&preset)) {
            Ok(()) => {
                let mut loaded = slider::load_presets(&self.project_dir);
                merge_presets(&mut loaded, &self.startup_presets);
                self.presets = loaded;
                self.status = format!(
                    "saved preset '{}' ({} values) to {}",
                    preset.name,
                    preset.values.len(),
                    path.display()
                );
            }
            Err(error) => self.status = format!("preset save failed: {error}"),
        }
    }

    fn save_project(&mut self) {
        if !self.edit_dirty {
            self.status = "no unsaved mesh edits".to_owned();
            return;
        }
        let target = self.session.source_nif().to_path_buf();
        let backup = target.with_extension("nif.modsmith.bak");
        if target.is_file()
            && let Err(error) = std::fs::copy(&target, &backup)
        {
            self.status = format!("backup failed: {error}");
            return;
        }
        let temp = target.with_extension("nif.modsmith.tmp");
        if let Err(error) = self.session.write_base_nif(&temp) {
            self.status = format!("save failed: {error}");
            let _ = std::fs::remove_file(&temp);
            return;
        }
        if let Err(error) = std::fs::rename(&temp, &target) {
            self.status = format!("save failed: {error}");
            let _ = std::fs::remove_file(&temp);
            return;
        }
        self.edit_dirty = false;
        self.session.reset_original_indices();
        self.status = format!(
            "saved project edits to {} (backup {})",
            target.display(),
            backup.display()
        );
    }

    fn save_project_as(&mut self, state: &mut WindowState, dest: PathBuf) {
        if !self.project_dir.is_dir() || self.session.set().shapes.is_empty() {
            self.status = "new project is empty: import clothing first".to_owned();
            return;
        }
        if dest.exists() {
            if !dest.is_dir() {
                self.status = format!("{} exists and is not a directory", dest.display());
                return;
            }
            if dest.read_dir().map(|mut entries| entries.next().is_some()).unwrap_or(false) {
                self.status = format!("{} exists and is not empty", dest.display());
                return;
            }
        }
        if let Err(error) = copy_dir_recursive(&self.project_dir, &dest) {
            self.status = format!("copy project failed: {error}");
            return;
        }
        let source_rel = self
            .session
            .source_nif()
            .strip_prefix(&self.project_dir)
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                PathBuf::from(
                    self.session
                        .source_nif()
                        .file_name()
                        .unwrap_or_else(|| std::ffi::OsStr::new("edited.nif")),
                )
            });
        let dest_source = dest.join(&source_rel);
        if let Err(error) = self.session.write_base_nif(&dest_source) {
            self.status = format!("save project as failed: {error}");
            return;
        }
        let set_name = self.session.set().name.clone();
        self.open_project(state, dest.clone(), Some(&set_name));
        if self.status.starts_with("opened ") {
            self.status = format!("saved project as {}", dest.display());
        }
    }

    fn export_nif(&mut self, raw: &str) {
        if self.session.set().shapes.is_empty() || !self.session.source_nif().is_file() {
            self.status = "nothing to export yet: File > Import Clothing... first".to_owned();
            return;
        }
        let mut path = expand_path(raw);
        if path.extension().is_none() {
            path = path.with_extension("nif");
        }
        let temp = std::env::temp_dir().join(format!(
            "modsmith-export-{}-{}.nif",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        if let Err(error) = self.session.write_base_nif(&temp) {
            self.status = format!("export staging failed: {error}");
            let _ = std::fs::remove_file(&temp);
            return;
        }
        let small = self.small_mode && self.session.set().gen_weights;
        let meshes = if small {
            self.session.morphed_meshes_small()
        } else {
            self.session.morphed_meshes()
        };
        let zaps = if self.mode == Mode::Edit {
            BTreeMap::new()
        } else if small {
            self.session.zapped_indices(true)
        } else {
            self.session.zapped_indices(false)
        };
        let result = modsmith_studio::morph::write_morphed_nif_from_source(
            &temp, &meshes, &path, None, &zaps,
        );
        let _ = std::fs::remove_file(&temp);
        match result {
            Ok(()) => self.status = format!("exported NIF to {}", path.display()),
            Err(error) => self.status = format!("export failed: {error}"),
        }
    }

    fn rebuild_gpu(&mut self, state: &mut WindowState) {
        self.sync_mannequin();
        let (vertices, indices, ranges) = self.mesh_data();
        let (mut max_vertices, mut max_indices) = self.session.max_mesh_counts();
        if let Some(mannequin) = &self.mannequin {
            let (extra_vertices, extra_indices) = mannequin.session.max_mesh_counts();
            max_vertices += extra_vertices;
            max_indices += extra_indices;
        }
        let device = state.gpu.device.clone();
        let queue = state.gpu.queue.clone();
        let gpu = create_gpu(
            device,
            queue,
            state.config.format,
            &vertices,
            &indices,
            max_vertices.max(65535),
            max_indices.max(262144),
            &self.font,
            &self.textures,
        );
        state.gpu = gpu;
        state.draw_ranges = ranges;
        state.preview_uploaded_revision = 0;
        state.preview_texture_bind_groups.clear();
        state._preview_texture_objects.clear();
        state._preview_texture_views.clear();
        self.apply_values_from_session(state);
    }

    fn open_project(&mut self, state: &mut WindowState, dir: PathBuf, set_name: Option<&str>) {
        let sets = match slider::load_slider_sets(&dir) {
            Ok(sets) => sets,
            Err(error) => {
                self.status = format!("open failed: {error}");
                return;
            }
        };
        if sets.is_empty() {
            self.status = format!("no slider sets found in {}", dir.display());
            return;
        }
        let current_set = self.session.set().name.clone();
        let target_name = set_name
            .map(str::to_owned)
            .filter(|wanted| sets.values().any(|set| set.name.eq_ignore_ascii_case(wanted)))
            .or_else(|| {
                sets.values()
                    .find(|set| set.name.eq_ignore_ascii_case(&current_set))
                    .map(|set| set.name.clone())
            })
            .unwrap_or_else(|| sets.keys().next().cloned().unwrap_or_default());
        let Some(set) = sets
            .values()
            .find(|set| set.name.eq_ignore_ascii_case(&target_name))
            .cloned()
        else {
            self.status = format!("slider set '{}' not found", target_name);
            return;
        };
        let old_values: Vec<(String, f32, f32)> = self
            .session
            .set()
            .sliders
            .iter()
            .enumerate()
            .map(|(index, slider)| {
                (
                    slider.name.clone(),
                    self.session.value(index),
                    self.session.small_value(index),
                )
            })
            .collect();
        let mut new_session = match MorphSession::load(&dir, &set) {
            Ok(session) => session,
            Err(error) => {
                self.status = format!("open failed: {error}");
                return;
            }
        };
        for (name, big, small) in old_values {
            new_session.set_value_by_name(&name, big);
            if set.gen_weights {
                new_session.set_small_value_by_name(&name, small);
            }
        }
        new_session.set_zap_removal(self.mode != Mode::Edit);
        let mut new_presets = slider::load_presets(&dir);
        merge_presets(&mut new_presets, &self.startup_presets);
        if let Some(mannequin_dir) = self.args.mannequin_dir.as_deref()
            && mannequin_dir != dir
        {
            let extra = slider::load_presets(mannequin_dir);
            merge_presets(&mut new_presets, &extra);
        }
        if let Some(mannequin) = &self.mannequin {
            let body_dir = mannequin.session.base_dir().to_path_buf();
            let extra = slider::load_presets(&body_dir);
            merge_presets(&mut new_presets, &extra);
        }
        let resolver = self.texture_resolver(&dir);
        let mut new_textures = Vec::new();
        let mut new_shape_textures = HashMap::new();
        let mut new_mannequin_textures = HashMap::new();
        if let Some(resolver) = &resolver {
            load_textures_from_nif(
                new_session.source_nif(),
                resolver,
                &mut new_textures,
                &mut new_shape_textures,
            );
            if let Some(mannequin) = &self.mannequin {
                load_textures_from_nif(
                    mannequin.session.source_nif(),
                    resolver,
                    &mut new_textures,
                    &mut new_mannequin_textures,
                );
            }
        }
        let paint_shape = self
            .args
            .paint_shape
            .clone()
            .filter(|name| set.shapes.iter().any(|shape| shape.name.eq_ignore_ascii_case(name)))
            .or_else(|| set.shapes.first().map(|shape| shape.name.clone()))
            .unwrap_or_default();
        let editor = match WeightEditor::open(new_session.source_nif(), &paint_shape) {
            Ok(editor) => Some(editor),
            Err(error) => {
                eprintln!("weight painting unavailable: {error}");
                None
            }
        };
        self.session = new_session;
        self.project_dir = dir.clone();
        self.args.dir = dir;
        self.presets = new_presets;
        self.textures = new_textures;
        self.shape_textures = new_shape_textures;
        self.mannequin_textures = new_mannequin_textures;
        self.editor = editor;
        self.paint_bone = 0;
        self.preset_index = None;
        self.selected = 0;
        self.scroll = 0;
        self.edit_shape = paint_shape;
        self.edit_tool = EditTool::Select;
        self.edit_selection.clear();
        self.edit_undo.clear();
        self.edit_redo.clear();
        self.selection_box = None;
        self.dragging_select = false;
        self.dragging_lasso = false;
        self.lasso_points.clear();
        self.dragging_brush_select = false;
        self.brush_select_subtract = false;
        self.selection_additive = false;
        self.selection_subtractive = false;
        self.dragging_edit = false;
        self.edit_dirty = false;
        self.edit_drag_offsets.clear();
        self.paint_mode = "add".to_owned();
        self.status = format!("opened {} / {}", self.project_dir.display(), set.name);

        // Rebuild GPU buffers/textures for the newly opened project.
        self.rebuild_gpu(state);
    }

    fn switch_mode(&mut self, mode: Mode) {
        if self.mode == Mode::Edit && mode != Mode::Edit {
            self.session.set_zap_removal(true);
        }
        if mode == Mode::Edit && self.mode != Mode::Edit {
            // Editing needs stable base vertex indices; zaps remove vertices.
            self.session.set_zap_removal(false);
        }
        self.mode = mode;
        self.scroll = 0;
        self.dragging_slider = false;
        self.dragging_paint = false;
        self.dragging_select = false;
        self.dragging_lasso = false;
        self.lasso_points.clear();
        self.dragging_brush_select = false;
        self.brush_select_subtract = false;
        self.selection_additive = false;
        self.selection_subtractive = false;
        self.dragging_edit = false;
        self.selection_box = None;
        self.status.clear();
    }

    fn mods_button_rects(&self, state_width: f32) -> Vec<(usize, f32, f32, f32, f32)> {
        let main_x = self.mods_sidebar_width();
        let available = (state_width - main_x - 16.0).max(80.0);
        let gap = 6.0f32;
        let min_width = 86.0f32;
        let cols = (((available + gap) / (min_width + gap)).floor() as usize).clamp(1, 10);
        let button_width = ((available - gap * (cols - 1) as f32) / cols as f32).min(118.0);
        let mut rects = Vec::new();
        for index in 0..12 {
            let row = index / cols;
            let col = index % cols;
            let x = main_x + 16.0 + col as f32 * (button_width + gap);
            let y = MODS_TOOLBAR_Y + row as f32 * (MODS_BUTTON_H + 4.0);
            rects.push((index, x, y, button_width, MODS_BUTTON_H));
        }
        rects
    }

    fn mods_toolbar_rows(&self, state_width: f32) -> usize {
        let main_x = self.mods_sidebar_width();
        let available = (state_width - main_x - 16.0).max(80.0);
        let gap = 6.0f32;
        let min_width = 86.0f32;
        let cols = (((available + gap) / (min_width + gap)).floor() as usize).clamp(1, 10);
        12usize.div_ceil(cols)
    }

    fn mods_list_top(&self, state_width: f32) -> f32 {
        let rows = self.mods_toolbar_rows(state_width);
        MODS_TOOLBAR_Y + rows as f32 * MODS_BUTTON_H + rows.saturating_sub(1) as f32 * 4.0 + 10.0
    }

    fn mods_sidebar_expanded(&self) -> bool {
        self.mods_sidebar_pinned || self.mods_sidebar_peek
    }

    fn mods_sidebar_width(&self) -> f32 {
        if self.mods_sidebar_expanded() {
            MODS_PANEL_WIDTH
        } else {
            SIDEBAR_COLLAPSED_W
        }
    }

    fn studio_sidebar_expanded(&self) -> bool {
        self.studio_sidebar_pinned || self.studio_sidebar_peek
    }

    fn studio_sidebar_width(&self) -> f32 {
        if self.studio_sidebar_expanded() {
            STUDIO_SIDEBAR_WIDTH
        } else {
            SIDEBAR_COLLAPSED_W
        }
    }

    /// Clickable "PRESET ..." bar between the slider subtitle and the slider list.
    fn studio_preset_button_rect(&self) -> (f32, f32, f32, f32) {
        (6.0, 71.0, STUDIO_SIDEBAR_WIDTH - 16.0, 18.0)
    }

    fn studio_preset_button_hit(&self, x: f32, y: f32) -> bool {
        if self.workspace != Workspace::Studio
            || self.mode != Mode::Sliders
            || self.session.slider_count() == 0
            || !self.studio_sidebar_expanded()
        {
            return false;
        }
        let (px, py, pw, ph) = self.studio_preset_button_rect();
        (px..=px + pw).contains(&x) && (py..=py + ph).contains(&y)
    }

    /// Top-bar "LOAD BODY / SET..." button in Studio.
    fn studio_load_body_button_rect(&self) -> (f32, f32, f32, f32) {
        (316.0, 3.0, 176.0, MENU_HEIGHT - 6.0)
    }

    fn studio_load_body_button_hit(&self, x: f32, y: f32) -> bool {
        if self.workspace != Workspace::Studio {
            return false;
        }
        let (bx, by, bw, bh) = self.studio_load_body_button_rect();
        (bx..=bx + bw).contains(&x) && (by..=by + bh).contains(&y)
    }

    /// Bottom-right Batch Build button shown in Sliders mode.
    fn studio_batch_button_rect(&self, state_width: f32, state_height: f32) -> (f32, f32, f32, f32) {
        (state_width - 150.0, state_height - 31.0, 138.0, 23.0)
    }

    fn studio_batch_button_hit(&self, x: f32, y: f32, state_width: f32, state_height: f32) -> bool {
        if self.workspace != Workspace::Studio || self.mode != Mode::Sliders {
            return false;
        }
        let (bx, by, bw, bh) = self.studio_batch_button_rect(state_width, state_height);
        (bx..=bx + bw).contains(&x) && (by..=by + bh).contains(&y)
    }

    fn sidebar_pin_hit(&self, x: f32, y: f32) -> bool {
        let (panel_width, expanded) = if self.workspace == Workspace::Mods {
            (MODS_PANEL_WIDTH, self.mods_sidebar_expanded())
        } else {
            (STUDIO_SIDEBAR_WIDTH, self.studio_sidebar_expanded())
        };
        expanded
            && x >= panel_width - 30.0
            && x <= panel_width - 6.0
            && (TITLE_Y - 4.0..=TITLE_Y + 20.0).contains(&y)
    }

    fn nexus_usage_text(&self) -> String {
        if !self.nexus_key_set {
            return "Nexus API: not connected (Settings > Nexus API key)".to_owned();
        }
        match &self.nexus_usage {
            Some(usage) => {
                let fmt = |remaining: Option<u32>, limit: Option<u32>| match (remaining, limit) {
                    (Some(r), Some(l)) => format!("{r}/{l}"),
                    (Some(r), None) => format!("{r}/?"),
                    (None, Some(l)) => format!("?/{l}"),
                    (None, None) => "?".to_owned(),
                };
                format!(
                    "Nexus API: hourly {}  daily {}",
                    fmt(usage.hourly_remaining, usage.hourly_limit),
                    fmt(usage.daily_remaining, usage.daily_limit)
                )
            }
            None => "Nexus API: key set (no usage yet)".to_owned(),
        }
    }

    fn mod_row_height(&self) -> f32 {
        (self.settings.mods_font_px + 14.0).max(24.0)
    }

    fn profile_row_height(&self) -> f32 {
        (self.settings.mods_font_px + 18.0).max(28.0)
    }

    fn mods_font_scale(&self) -> f32 {
        self.settings.mods_font_px / 12.0
    }

    fn selected_shape_index(&self) -> Option<usize> {
        self.session
            .set()
            .shapes
            .iter()
            .position(|shape| shape.name.eq_ignore_ascii_case(&self.edit_shape))
    }

    fn set_edit_shape(&mut self, shape: &str) {
        if !self.edit_shape.eq_ignore_ascii_case(shape) {
            self.edit_shape = shape.to_owned();
            self.edit_selection.clear();
            self.selection_box = None;
            self.edit_drag_offsets.clear();
        }
    }

    fn current_edit_mesh(&self) -> Option<Mesh> {
        self.current_meshes()
            .into_iter()
            .find(|mesh| mesh.name.eq_ignore_ascii_case(&self.edit_shape))
    }

    fn apply_edit_offsets(&mut self, offsets: &[(u16, glam::Vec3)], record: bool) -> bool {
        if offsets.is_empty() {
            return false;
        }
        let shape = self.edit_shape.clone();
        match self.session.add_base_offsets(&shape, offsets) {
            Ok(()) => {
                if record {
                    self.edit_undo.push(EditAction {
                        shape,
                        offsets: offsets.to_vec(),
                    });
                    if self.edit_undo.len() > 120 {
                        self.edit_undo.remove(0);
                    }
                    self.edit_redo.clear();
                }
                self.edit_dirty = true;
                true
            }
            Err(error) => {
                self.status = format!("edit failed: {error}");
                false
            }
        }
    }

    fn edit_undo_action(&mut self, state: &mut WindowState) {
        let Some(action) = self.edit_undo.pop() else {
            self.status = "nothing to undo".to_owned();
            return;
        };
        let inverse: Vec<(u16, glam::Vec3)> = action
            .offsets
            .iter()
            .map(|(index, delta)| (*index, -*delta))
            .collect();
        if let Err(error) = self.session.add_base_offsets(&action.shape, &inverse) {
            self.status = format!("undo failed: {error}");
            return;
        }
        self.edit_dirty = true;
        self.status = format!("undo edit ({})", action.shape);
        self.edit_redo.push(action);
        self.apply_values_from_session(state);
    }

    fn edit_redo_action(&mut self, state: &mut WindowState) {
        let Some(action) = self.edit_redo.pop() else {
            self.status = "nothing to redo".to_owned();
            return;
        };
        if let Err(error) = self.session.add_base_offsets(&action.shape, &action.offsets) {
            self.status = format!("redo failed: {error}");
            return;
        }
        self.edit_dirty = true;
        self.status = format!("redo edit ({})", action.shape);
        self.edit_undo.push(action);
        self.apply_values_from_session(state);
    }

    fn apply_edit_drag(&mut self, state: &mut WindowState, dx: f32, dy: f32) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        let Some(mesh) = self.current_edit_mesh() else {
            return;
        };
        let (_, radius) = self.scene_geometry();
        let world_per_pixel = 2.0
            * (2.6 / self.zoom.max(0.01))
            * 22.5f32.to_radians().tan()
            / state.height.max(1.0)
            * radius;
        let offsets: Vec<(u16, glam::Vec3)> = match self.edit_tool {
            EditTool::Select
            | EditTool::Smooth
            | EditTool::Lasso
            | EditTool::Brush
            | EditTool::Flatten
            | EditTool::Pinch => Vec::new(),
            EditTool::Move => {
                let world_delta =
                    glam::Vec3::new(dx * world_per_pixel, -dy * world_per_pixel, 0.0);
                let delta = self
                    .rotation_matrix()
                    .inverse()
                    .transform_vector3(world_delta);
                self.edit_selection
                    .iter()
                    .filter(|index| (**index as usize) < mesh.positions.len())
                    .map(|index| (*index, delta))
                    .collect()
            }
            EditTool::Inflate | EditTool::Deflate => {
                // Use the dominant drag axis: up or right = tool direction,
                // down or left = opposite. This keeps inflate/deflate responsive
                // whether the user drags vertically or horizontally.
                let drive = if dy.abs() >= dx.abs() { -dy } else { dx };
                let sign = if self.edit_tool == EditTool::Inflate { 1.0 } else { -1.0 };
                let amount = sign * drive * world_per_pixel * self.settings.inflate_drag_scale;
                self.edit_selection
                    .iter()
                    .filter_map(|index| {
                        let normal = mesh.normals.get(*index as usize)?;
                        Some((*index, glam::Vec3::from(*normal) * amount))
                    })
                    .collect()
            }
        };
        if offsets.is_empty() {
            return;
        }
        if self.apply_edit_offsets(&offsets, false) {
            for (index, delta) in offsets {
                *self.edit_drag_offsets.entry(index).or_insert(glam::Vec3::ZERO) += delta;
            }
            let verb = match self.edit_tool {
                EditTool::Inflate => "inflating",
                EditTool::Deflate => "deflating",
                EditTool::Move => "moving",
                _ => "editing",
            };
            self.status = format!("{verb} {} selected vertices", self.edit_selection.len());
            self.apply_values_from_session(state);
        }
    }

    fn one_pixel_step(&self, state: &WindowState) -> f32 {
        let (_, radius) = self.scene_geometry();
        2.0 * (2.6 / self.zoom.max(0.01)) * 22.5f32.to_radians().tan()
            / state.height.max(1.0)
            * radius
    }

    fn nudge_selected(&mut self, state: &mut WindowState, amount: f32) {
        if self.edit_selection.is_empty() {
            self.status = "select vertices first (tool 1: drag a box)".to_owned();
            return;
        }
        let Some(mesh) = self.current_edit_mesh() else {
            return;
        };
        let offsets: Vec<(u16, glam::Vec3)> = self
            .edit_selection
            .iter()
            .filter_map(|index| {
                let normal = mesh.normals.get(*index as usize)?;
                Some((*index, glam::Vec3::from(*normal) * amount))
            })
            .collect();
        if self.apply_edit_offsets(&offsets, true) {
            self.status = format!(
                "{} {} selected vertices by {:.2}",
                if amount >= 0.0 { "inflated" } else { "deflated" },
                offsets.len(),
                amount.abs()
            );
            self.apply_values_from_session(state);
        }
    }

    fn apply_smooth_tool(&mut self, state: &mut WindowState) {
        if self.edit_selection.is_empty() {
            self.status = "select vertices first (tool 1: drag a box)".to_owned();
            return;
        }
        let Some(mesh) = self.current_edit_mesh() else {
            return;
        };
        let vertex_count = mesh.positions.len();
        let mut adjacency: Vec<Vec<u32>> = vec![Vec::new(); vertex_count];
        for tri in mesh.indices.as_chunks::<3>().0 {
            for &(a, b) in &[(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                let (a, b) = (a as usize, b as usize);
                if a < vertex_count && b < vertex_count {
                    adjacency[a].push(b as u32);
                    adjacency[b].push(a as u32);
                }
            }
        }
        let mut offsets: Vec<(u16, glam::Vec3)> = Vec::new();
        for &index in &self.edit_selection {
            let i = index as usize;
            if i >= vertex_count || adjacency[i].is_empty() {
                continue;
            }
            let mut sum = glam::Vec3::ZERO;
            let mut count = 0usize;
            for &neighbor in &adjacency[i] {
                let j = neighbor as usize;
                if j < vertex_count {
                    sum += glam::Vec3::from(mesh.positions[j]);
                    count += 1;
                }
            }
            if count == 0 {
                continue;
            }
            let average = sum / count as f32;
            let current = glam::Vec3::from(mesh.positions[i]);
            let delta = (average - current) * self.settings.smooth_strength;
            if delta.length_squared() > 1e-10 {
                offsets.push((index, delta));
            }
        }
        if self.apply_edit_offsets(&offsets, true) {
            self.status = format!(
                "smoothed {} vertex/vertices on {}",
                offsets.len(),
                self.edit_shape
            );
            self.apply_values_from_session(state);
        } else {
            self.status = "nothing to smooth in selection".to_owned();
        }
    }

    fn apply_flatten_tool(&mut self, state: &mut WindowState) {
        if self.edit_selection.is_empty() {
            self.status = "select vertices first (tool 1: drag a box, 6 lasso, 7 brush)".to_owned();
            return;
        }
        let Some(mesh) = self.current_edit_mesh() else {
            return;
        };
        let vertex_count = mesh.positions.len();
        let selected: Vec<usize> = self
            .edit_selection
            .iter()
            .map(|index| *index as usize)
            .filter(|index| *index < vertex_count)
            .collect();
        if selected.is_empty() {
            return;
        }
        let mut centroid = glam::Vec3::ZERO;
        let mut normal_sum = glam::Vec3::ZERO;
        for &index in &selected {
            centroid += glam::Vec3::from(mesh.positions[index]);
            if let Some(normal) = mesh.normals.get(index) {
                normal_sum += glam::Vec3::from(*normal);
            }
        }
        centroid /= selected.len() as f32;
        let plane_normal = if normal_sum.length_squared() > 1e-8 {
            normal_sum.normalize()
        } else {
            glam::Vec3::Z
        };
        let mut offsets: Vec<(u16, glam::Vec3)> = Vec::new();
        for &index in &selected {
            let position = glam::Vec3::from(mesh.positions[index]);
            let distance = (centroid - position).dot(plane_normal);
            let delta = plane_normal * (distance * 0.5);
            if delta.length_squared() > 1e-10 {
                offsets.push((index as u16, delta));
            }
        }
        if self.apply_edit_offsets(&offsets, true) {
            self.status = format!(
                "flattened {} vertex/vertices toward average plane on {}",
                offsets.len(),
                self.edit_shape
            );
            self.apply_values_from_session(state);
        } else {
            self.status = "selection is already flat".to_owned();
        }
    }

    fn apply_pinch_tool(&mut self, state: &mut WindowState) {
        if self.edit_selection.is_empty() {
            self.status = "select vertices first (tool 1: drag a box, 6 lasso, 7 brush)".to_owned();
            return;
        }
        let Some(mesh) = self.current_edit_mesh() else {
            return;
        };
        let vertex_count = mesh.positions.len();
        let selected: Vec<usize> = self
            .edit_selection
            .iter()
            .map(|index| *index as usize)
            .filter(|index| *index < vertex_count)
            .collect();
        if selected.is_empty() {
            return;
        }
        let mut centroid = glam::Vec3::ZERO;
        let mut normal_sum = glam::Vec3::ZERO;
        for &index in &selected {
            centroid += glam::Vec3::from(mesh.positions[index]);
            if let Some(normal) = mesh.normals.get(index) {
                normal_sum += glam::Vec3::from(*normal);
            }
        }
        centroid /= selected.len() as f32;
        let plane_normal = if normal_sum.length_squared() > 1e-8 {
            normal_sum.normalize()
        } else {
            glam::Vec3::Z
        };
        let mut offsets: Vec<(u16, glam::Vec3)> = Vec::new();
        for &index in &selected {
            let position = glam::Vec3::from(mesh.positions[index]);
            let toward = centroid - position;
            // Keep the pinch tangential to the selection surface so thin
            // clothing does not collapse toward its interior.
            let tangential = toward - plane_normal * toward.dot(plane_normal);
            let delta = tangential * 0.25;
            if delta.length_squared() > 1e-10 {
                offsets.push((index as u16, delta));
            }
        }
        if self.apply_edit_offsets(&offsets, true) {
            self.status = format!(
                "pinched {} vertex/vertices toward selection center on {}",
                offsets.len(),
                self.edit_shape
            );
            self.apply_values_from_session(state);
        } else {
            self.status = "nothing to pinch in selection".to_owned();
        }
    }

    fn projected_mesh_points(&self, state: &WindowState, mesh: &Mesh) -> Vec<Option<(f32, f32)>> {
        let mvp = self.compute_mvp(state);
        mesh.positions
            .iter()
            .map(|position| {
                let clip = mvp * glam::Vec4::new(position[0], position[1], position[2], 1.0);
                if clip.w <= 1e-5 {
                    return None;
                }
                let ndc = clip.truncate() / clip.w;
                let sx = (ndc.x * 0.5 + 0.5) * state.width;
                let sy = (1.0 - (ndc.y * 0.5 + 0.5)) * state.height;
                Some((sx, sy))
            })
            .collect()
    }

    fn finish_selection_box(&mut self, state: &mut WindowState) {
        self.dragging_select = false;
        let additive = self.selection_additive;
        let subtractive = self.selection_subtractive;
        self.selection_additive = false;
        self.selection_subtractive = false;
        let Some((start, end)) = self.selection_box.take() else {
            return;
        };
        let min_x = start.0.min(end.0);
        let max_x = start.0.max(end.0);
        let min_y = start.1.min(end.1);
        let max_y = start.1.max(end.1);
        let Some(mesh) = self.current_edit_mesh() else {
            return;
        };
        let projected = self.projected_mesh_points(state, &mesh);
        let mut selection = if additive || subtractive {
            self.edit_selection.clone()
        } else {
            BTreeSet::new()
        };
        for (index, point) in projected.iter().enumerate() {
            let Some((sx, sy)) = *point else {
                continue;
            };
            if sx >= self.studio_sidebar_width()
                && sx >= min_x
                && sx <= max_x
                && sy >= min_y
                && sy <= max_y
            {
                if subtractive {
                    selection.remove(&(index as u16));
                } else {
                    selection.insert(index as u16);
                }
            }
        }
        let count = selection.len();
        self.edit_selection = selection;
        self.status = format!(
            "{} {count} vertex/vertices on {}",
            if subtractive {
                "removed/selected"
            } else if additive {
                "added to selection;"
            } else {
                "selected"
            },
            self.edit_shape
        );
        self.apply_values_from_session(state);
    }

    fn brush_select_at_cursor(&mut self, state: &WindowState) {
        let Some(mesh) = self.current_edit_mesh() else {
            return;
        };
        let projected = self.projected_mesh_points(state, &mesh);
        let cx = self.cursor.x as f32;
        let cy = self.cursor.y as f32;
        let radius_sq = self.brush_radius * self.brush_radius;
        for (index, point) in projected.iter().enumerate() {
            let Some((sx, sy)) = *point else {
                continue;
            };
            if sx < self.studio_sidebar_width() {
                continue;
            }
            let dx = sx - cx;
            let dy = sy - cy;
            if dx * dx + dy * dy <= radius_sq {
                let index = index as u16;
                if self.brush_select_subtract {
                    self.edit_selection.remove(&index);
                } else {
                    self.edit_selection.insert(index);
                }
            }
        }
    }

    fn finish_lasso_selection(&mut self, state: &mut WindowState) {
        self.dragging_lasso = false;
        let polygon = std::mem::take(&mut self.lasso_points);
        let additive = self.selection_additive;
        let subtractive = self.selection_subtractive;
        self.selection_additive = false;
        self.selection_subtractive = false;
        if polygon.len() < 3 {
            self.status = "lasso needs at least 3 points (drag a loop around vertices)".to_owned();
            return;
        }
        let Some(mesh) = self.current_edit_mesh() else {
            return;
        };
        let projected = self.projected_mesh_points(state, &mesh);
        let mut selection = if additive || subtractive {
            self.edit_selection.clone()
        } else {
            BTreeSet::new()
        };
        let count_before = selection.len();
        for (index, point) in projected.iter().enumerate() {
            let Some((sx, sy)) = *point else {
                continue;
            };
            if sx < self.studio_sidebar_width() {
                continue;
            }
            if point_in_polygon(sx, sy, &polygon) {
                if subtractive {
                    selection.remove(&(index as u16));
                } else {
                    selection.insert(index as u16);
                }
            }
        }
        let total = selection.len();
        self.edit_selection = selection;
        self.status = format!(
            "lasso {} vertices on {} ({} selected total)",
            if total >= count_before {
                format!("added {}", total - count_before)
            } else {
                format!("removed {}", count_before - total)
            },
            self.edit_shape,
            total
        );
        self.apply_values_from_session(state);
    }

    fn apply_values_from_session(&mut self, state: &mut WindowState) {
        self.sync_mannequin();
        let (vertices, indices, ranges) = self.mesh_data();
        state
            .gpu
            .queue
            .write_buffer(&state.gpu.mesh.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        state
            .gpu
            .queue
            .write_buffer(&state.gpu.mesh.index_buffer, 0, bytemuck::cast_slice(&indices));
        state.gpu.mesh.index_count = indices.len() as u32;
        state.draw_ranges = ranges;
        let title = match self.mode {
            Mode::Sliders => {
                if let Some(s) = self.session.set().sliders.get(self.selected) {
                    let variant = if self.session.set().gen_weights {
                        if self.small_mode { " [small]" } else { " [big]" }
                    } else {
                        ""
                    };
                    format!(
                        "ModSmith Studio — Sliders — {} — {}: {:.0}%{}",
                        self.session.set().name,
                        s.name,
                        self.current_value(self.selected),
                        variant
                    )
                } else if self.session.set().shapes.is_empty() {
                    format!(
                        "ModSmith Studio — {} — empty mannequin (File > Import Clothing)",
                        self.session.set().name
                    )
                } else {
                    format!(
                        "ModSmith Studio — {} — static outfit (no sliders; TAB Edit)",
                        self.session.set().name
                    )
                }
            }
            Mode::Weights => {
                let bone = self
                    .editor
                    .as_ref()
                    .and_then(|e| e.bones().get(self.paint_bone))
                    .map(String::as_str)
                    .unwrap_or("-");
                format!("ModSmith Studio — weights — {} ({})", bone, self.paint_mode)
            }
            Mode::Edit => format!(
                "ModSmith Studio — edit — {} — {} — {} selected",
                self.edit_shape,
                self.edit_tool.label(),
                self.edit_selection.len()
            ),
        };
        state.window.set_title(&title);
    }

    fn update_scroll(&mut self, state: &WindowState) {
        let list_top = if self.mode == Mode::Edit { EDIT_LIST_TOP } else { LIST_TOP };
        let visible = ((state.height - list_top - 8.0) / ROW_HEIGHT).floor().max(1.0) as usize;
        let selected = match self.mode {
            Mode::Sliders => self.selected,
            Mode::Weights => self.paint_bone,
            Mode::Edit => self.selected_shape_index().unwrap_or(0),
        };
        if selected < self.scroll {
            self.scroll = selected;
        } else if selected >= self.scroll + visible {
            self.scroll = selected + 1 - visible;
        }
        let count = match self.mode {
            Mode::Sliders => self.session.slider_count(),
            Mode::Weights => self.editor.as_ref().map(|e| e.bones().len()).unwrap_or(0),
            Mode::Edit => self.session.set().shapes.len(),
        };
        let max_scroll = count.saturating_sub(visible);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    fn draw_topbar(
        &self,
        ui: &mut UiBuilder,
        state: &WindowState,
        screen: (f32, f32),
        right_hint_active: &str,
        right_hint_inactive: &str,
    ) {
        ui.rect(0.0, 0.0, state.width, MENU_HEIGHT, [0.075, 0.085, 0.11], screen);
        ui.rect(0.0, MENU_HEIGHT - 1.0, state.width, 1.0, [0.22, 0.26, 0.32], screen);
        if self.menu_open {
            ui.rect(0.0, 0.0, FILE_BUTTON_WIDTH, MENU_HEIGHT, [0.20, 0.24, 0.30], screen);
        }
        ui.logo(4.0, 3.0, 20.0, 20.0, screen);
        ui.text("File", 29.0, 6.0, 1.35, [0.95, 0.95, 0.95], screen);
        let mut tabs = vec![("Mods", MODS_TAB_X, MODS_TAB_W, self.workspace == Workspace::Mods)];
        if self.studio_tools_available() {
            tabs.push(("Studio", STUDIO_TAB_X, STUDIO_TAB_W, self.workspace == Workspace::Studio));
            tabs.push(("Materials", MATERIALS_TAB_X, MATERIALS_TAB_W, self.workspace == Workspace::Materials));
            tabs.push(("Records", RECORDS_TAB_X, RECORDS_TAB_W, self.workspace == Workspace::Records));
        }
        for (label, x, width, active) in tabs {
            ui.rect(
                x,
                3.0,
                width,
                MENU_HEIGHT - 6.0,
                if active { [0.22, 0.30, 0.38] } else { [0.10, 0.12, 0.16] },
                screen,
            );
            ui.text(label, x + 8.0, 6.0, 1.25, if active { [1.0, 0.94, 0.72] } else { [0.70, 0.76, 0.82] }, screen);
        }
        match self.workspace {
            Workspace::Mods => {
                ui.text(
                    right_hint_active,
                    state.width - 210.0,
                    6.0,
                    1.1,
                    [0.58, 0.68, 0.74],
                    screen,
                );
            }
            Workspace::Studio => {
                ui.text(
                    if self.layers_open { right_hint_active } else { right_hint_inactive },
                    state.width - 132.0,
                    6.0,
                    1.15,
                    [0.58, 0.68, 0.74],
                    screen,
                );
            }
            Workspace::Materials => {
                ui.text(
                    "Ctrl+M: new target",
                    state.width - 175.0,
                    6.0,
                    1.05,
                    [0.58, 0.68, 0.74],
                    screen,
                );
            }
            Workspace::Records => {
                ui.text(
                    "F5: refresh · Esc: back",
                    state.width - 180.0,
                    6.0,
                    1.05,
                    [0.58, 0.68, 0.74],
                    screen,
                );
            }
        }
    }

    fn draw_menu_popup(&self, ui: &mut UiBuilder, state: &WindowState, screen: (f32, f32)) {
        if !self.menu_open {
            return;
        }
        let popup_height = MenuAction::ALL.len() as f32 * MENU_ITEM_HEIGHT;
        ui.rect(0.0, MENU_HEIGHT, MENU_WIDTH, popup_height, [0.10, 0.12, 0.16], screen);
        ui.rect(0.0, MENU_HEIGHT, MENU_WIDTH, 1.0, [0.30, 0.35, 0.42], screen);
        ui.rect(MENU_WIDTH - 1.0, MENU_HEIGHT, 1.0, popup_height, [0.30, 0.35, 0.42], screen);
        let _ = state;
        for (index, action) in MenuAction::ALL.iter().enumerate() {
            let y = MENU_HEIGHT + index as f32 * MENU_ITEM_HEIGHT;
            let hovered = (self.cursor.x as f32) <= MENU_WIDTH
                && (self.cursor.y as f32) >= y
                && (self.cursor.y as f32) < y + MENU_ITEM_HEIGHT;
            if hovered {
                ui.rect(0.0, y, MENU_WIDTH, MENU_ITEM_HEIGHT, [0.20, 0.25, 0.32], screen);
            }
            ui.text(action.label(), 10.0, y + 5.0, 1.15, [0.92, 0.94, 0.96], screen);
        }
    }

    fn build_mods_ui(&self, ui: &mut UiBuilder, state: &WindowState, screen: (f32, f32)) {
        ui.rect(0.0, 0.0, state.width, state.height, [0.04, 0.05, 0.07], screen);
        let mods_hint = if self.studio_tools_available() {
            "F5: refresh   Tab: Studio"
        } else {
            "F5: refresh"
        };
        self.draw_topbar(ui, state, screen, mods_hint, "");
        ui.text(
            "Mods & Profiles",
            WORKSPACE_TITLE_X,
            6.0,
            1.25,
            [0.85, 0.90, 0.94],
            screen,
        );
        let mods_panel = self.mods_sidebar_width();
        let mods_expanded = self.mods_sidebar_expanded();
        // Left profile panel (pinned or hover-peeking)
        ui.rect(0.0, MENU_HEIGHT, mods_panel, state.height - MENU_HEIGHT, [0.07, 0.085, 0.11], screen);
        ui.rect(mods_panel - 2.0, MENU_HEIGHT, 2.0, state.height - MENU_HEIGHT, [0.22, 0.26, 0.32], screen);
        let profile_row_height = self.profile_row_height();
        let font_scale = self.mods_font_scale();
        let detail_scale = ((self.settings.mods_font_px - 2.0).max(7.0)) / 12.0;
        if mods_expanded {
            ui.text("PROFILES", 10.0, TITLE_Y, 1.45, [0.95, 0.95, 0.95], screen);
            ui.text("Click a profile to inspect/toggle mods", 10.0, SUBTITLE_Y, 1.0, [0.65, 0.72, 0.80], screen);
            for (index, profile) in self.profiles.iter().enumerate() {
                let y = LIST_TOP - 8.0 + index as f32 * profile_row_height;
                if y + profile_row_height > state.height - 32.0 {
                    break;
                }
                let selected = index == self.selected_profile;
                if selected {
                    ui.rect(4.0, y, MODS_PANEL_WIDTH - 12.0, profile_row_height - 3.0, [0.20, 0.26, 0.34], screen);
                }
                let max_label = (((MODS_PANEL_WIDTH - 84.0) / (self.settings.mods_font_px * 0.62)).floor() as usize).max(6);
                let label: String = profile.name.chars().take(max_label).collect();
                ui.text(&label, 10.0, y + 2.0, font_scale, if selected { [1.0, 0.94, 0.74] } else { [0.82, 0.87, 0.92] }, screen);
                let detail = format!("{}  ({} mod(s))", profile.game, profile.mods.len());
                ui.text(&detail, 10.0, y + 2.0 + self.settings.mods_font_px + 1.0, detail_scale, [0.58, 0.66, 0.74], screen);
                let (bx, by, bw, bh) = self.profile_play_rect(y);
                let busy = self
                    .play_in_progress
                    .as_deref()
                    .is_some_and(|active| active.eq_ignore_ascii_case(&profile.name));
                ui.rect(
                    bx,
                    by,
                    bw,
                    bh,
                    if busy { [0.26, 0.22, 0.13] } else { [0.14, 0.30, 0.22] },
                    screen,
                );
                ui.text(
                    if busy { "..." } else { "Play" },
                    bx + if busy { 18.0 } else { 12.0 },
                    by + 3.0,
                    0.95,
                    if busy { [0.95, 0.85, 0.55] } else { [0.75, 0.95, 0.80] },
                    screen,
                );
            }
            if self.profiles.is_empty() {
                ui.text("no profiles in store", 10.0, LIST_TOP, 1.05, [0.65, 0.72, 0.80], screen);
            }
            ui.rect(MODS_PANEL_WIDTH - 28.0, TITLE_Y - 3.0, 22.0, 19.0, if self.mods_sidebar_pinned { [0.26, 0.34, 0.42] } else { [0.14, 0.16, 0.20] }, screen);
            ui.text("P", MODS_PANEL_WIDTH - 21.0, TITLE_Y + 1.0, 1.0, if self.mods_sidebar_pinned { [1.0, 0.90, 0.55] } else { [0.70, 0.75, 0.80] }, screen);
        } else {
            ui.rect(0.0, TITLE_Y, 6.0, 46.0, [0.20, 0.26, 0.33], screen);
        }
        // Main toolbar + mods list
        let rows_list = self.mods_display_rows();
        let total_mod_count = self
            .mods
            .iter()
            .filter(|record| self.mod_record_matches_profile(record))
            .count();
        let mod_count = self
            .mods
            .iter()
            .filter(|record| {
                self.mod_record_matches_profile(record) && self.mod_matches_search(record)
            })
            .count();
        let profile_name = self.mods_profile_name().unwrap_or_else(|| "(no profile)".to_owned());
        let view_label = if self.settings.mods_group_by_category { "category" } else { "load order" };
        let title = if self.mod_search.trim().is_empty() {
            format!("MODS - profile '{}' ({} mod(s), sorted by {})", profile_name, total_mod_count, view_label)
        } else {
            format!(
                "MODS - profile '{}' ({} match(es) of {}, sorted by {})",
                profile_name, mod_count, total_mod_count, view_label
            )
        };
        ui.text(&title, mods_panel + 16.0, TITLE_Y, 1.45, [0.95, 0.95, 0.95], screen);
        let (sx, sy, sw, sh) = self.mods_search_rect(state.width);
        ui.rect(
            sx,
            sy,
            sw,
            sh,
            if self.mod_search_active {
                [0.10, 0.15, 0.21]
            } else {
                [0.065, 0.085, 0.11]
            },
            screen,
        );
        if self.mod_search_active {
            ui.rect(sx, sy, sw, 1.5, [0.40, 0.65, 0.88], screen);
            ui.rect(sx, sy + sh - 1.5, sw, 1.5, [0.40, 0.65, 0.88], screen);
        }
        let search_chars = (((sw - 16.0) / 6.4).floor() as usize).max(10);
        let search_text = if self.mod_search.is_empty() {
            if self.mod_search_active {
                "Search mods... _".to_owned()
            } else {
                "Search mods  (Ctrl+F)".to_owned()
            }
        } else {
            let suffix = if self.mod_search_active { "_" } else { "" };
            format!("Search: {}{}", self.mod_search, suffix)
        };
        let search_text: String = search_text.chars().take(search_chars).collect();
        let search_color = if self.mod_search_active || !self.mod_search.is_empty() {
            [1.0, 0.94, 0.78]
        } else {
            [0.48, 0.56, 0.65]
        };
        ui.text(&search_text, sx + 7.0, sy + 4.0, 0.98, search_color, screen);
        let buttons = [
            "Refresh",
            "Deploy",
            "Purge",
            "Sync Plugins",
            "Add Mod...",
            "New Profile...",
            if self.settings.mods_group_by_category { "View: Load Order" } else { "View: Category" },
            "Collections...",
            "Nexus...",
            "Materials...",
            "Export...",
            "Import...",
        ];
        let collection_warning_count = self.collection_warning_lines().len();
        let studio_available = self.studio_tools_available();
        for (index, x, y, width, height) in self.mods_button_rects(state.width) {
            let warning_button = index == 9 && collection_warning_count > 0;
            let disabled_tool = index == 9 && !studio_available;
            ui.rect(
                x,
                y,
                width,
                height,
                if disabled_tool {
                    [0.095, 0.105, 0.125]
                } else if warning_button {
                    [0.30, 0.20, 0.08]
                } else {
                    [0.14, 0.19, 0.25]
                },
                screen,
            );
            let raw = buttons[index];
            let short = match index {
                3 if width < 100.0 => "Sync",
                4 if width < 100.0 => "Add Mod",
                5 if width < 100.0 => "New Prof",
                6 if width < 110.0 => if self.settings.mods_group_by_category { "Load Order" } else { "Category" },
                9 if warning_button && width < 110.0 => "Coll [!]",
                9 if width < 110.0 => "Collections",
                10 if width < 100.0 => "Nexus",
                11 if width < 110.0 => "Materials",
                _ => raw,
            };
            let max_chars = (((width - 10.0) / 6.5).floor() as usize).max(3);
            let label: String = short.chars().take(max_chars).collect();
            let scale = if width < 82.0 { 0.85 } else { 1.05 };
            ui.text(
                &label,
                x + 7.0,
                y + 5.0,
                scale,
                if disabled_tool {
                    [0.40, 0.44, 0.48]
                } else if warning_button {
                    [1.0, 0.86, 0.55]
                } else {
                    [0.90, 0.94, 0.97]
                },
                screen,
            );
        }
        let mod_row_height = self.mod_row_height();
        let list_top = self.mods_list_top(state.width);
        let visible = ((state.height - list_top - 34.0) / mod_row_height).floor().max(1.0) as usize;
        for row in 0..visible {
            let index = self.mod_scroll + row;
            let Some(entry) = rows_list.get(index) else {
                break;
            };
            let y = list_top + row as f32 * mod_row_height;
            match entry {
                ModsRow::Header { category, count } => {
                    let collapsed = self.category_collapsed(category);
                    ui.rect(mods_panel + 8.0, y - 1.0, state.width - mods_panel - 16.0, mod_row_height - 2.0, [0.12, 0.15, 0.20], screen);
                    let header = format!("[{}] {category}  ({count})", if collapsed { "+" } else { "-" });
                    ui.text(&header, mods_panel + 14.0, y + 3.0, (font_scale * 0.92).max(0.75), [1.0, 0.86, 0.58], screen);
                }
                ModsRow::Mod { record, enabled, load_number } => {
                    let selected = self.selected_mod.as_deref() == Some(record.id.as_str());
                    if selected {
                        ui.rect(mods_panel + 8.0, y - 1.0, state.width - mods_panel - 16.0, mod_row_height - 2.0, [0.16, 0.23, 0.32], screen);
                        ui.rect(mods_panel + 8.0, y - 1.0, 3.0, mod_row_height - 2.0, [0.55, 0.80, 0.95], screen);
                    } else if (row % 2) == 0 {
                        ui.rect(mods_panel + 8.0, y - 1.0, state.width - mods_panel - 16.0, mod_row_height - 2.0, [0.065, 0.08, 0.105], screen);
                    }
                    let number_text = load_number
                        .map(|number| format!("#{number}"))
                        .unwrap_or_else(|| "--".to_owned());
                    ui.text(
                        &number_text,
                        mods_panel + 12.0,
                        y + 3.0,
                        (font_scale * 0.85).max(0.72),
                        if *enabled { [0.74, 0.82, 0.90] } else { [0.42, 0.47, 0.52] },
                        screen,
                    );
                    ui.text(
                        &format!("[{}]", if *enabled { "x" } else { " " }),
                        mods_panel + 54.0,
                        y + 3.0,
                        font_scale,
                        if *enabled { [0.60, 0.92, 0.65] } else { [0.48, 0.53, 0.58] },
                        screen,
                    );
                    let meta_width = if self.settings.mods_group_by_category { 0.0 } else { 170.0 };
                    let max_name_chars = (((state.width - mods_panel - 260.0 - meta_width).max(120.0)) / (self.settings.mods_font_px * 0.62)).max(12.0) as usize;
                    let name: String = record.name.chars().take(max_name_chars).collect();
                    ui.text(
                        &name,
                        mods_panel + 88.0,
                        y + 3.0,
                        font_scale,
                        if selected {
                            [1.0, 0.96, 0.80]
                        } else if *enabled {
                            [0.92, 0.95, 0.97]
                        } else {
                            [0.62, 0.67, 0.72]
                        },
                        screen,
                    );
                    if !self.settings.mods_group_by_category {
                        let category = self.mod_category_label(record);
                        ui.text(category, state.width - 180.0, y + 4.0, detail_scale, [0.58, 0.66, 0.74], screen);
                    }
                }
            }
        }
        if rows_list.is_empty() {
            if !self.mod_search.trim().is_empty() {
                let message: String = format!(
                    "no mods match search '{}' (Esc clears)",
                    self.mod_search.trim()
                )
                .chars()
                .take(80)
                .collect();
                ui.text(&message, mods_panel + 16.0, list_top, 1.05, [1.0, 0.78, 0.58], screen);
            } else {
                let game_note = self.profiles.get(self.selected_profile).map(|p| p.game.as_str()).unwrap_or("");
                ui.text(&format!("no mods for game '{}' in the store", game_note), mods_panel + 16.0, list_top, 1.05, [0.65, 0.72, 0.80], screen);
            }
        }
        if let Some(drag) = &self.mod_drag
            && drag.dragging
        {
            if drag.pointer_y >= list_top
                && drag.pointer_y <= list_top + visible as f32 * mod_row_height
            {
                let row = ((drag.pointer_y - list_top) / mod_row_height).floor() as usize;
                let index = self.mod_scroll + row;
                if let Some(ModsRow::Mod {
                    record,
                    enabled: true,
                    ..
                }) = rows_list.get(index)
                    && record.id != drag.mod_id
                    && self.mod_category_label(record) == drag.category
                {
                    let row_top = list_top + row as f32 * mod_row_height;
                    let after = drag.pointer_y > row_top + mod_row_height * 0.5;
                    let line_y = if after {
                        row_top + mod_row_height - 2.0
                    } else {
                        row_top
                    };
                    ui.rect(
                        mods_panel + 8.0,
                        line_y,
                        state.width - mods_panel - 16.0,
                        3.0,
                        [0.55, 0.90, 0.65],
                        screen,
                    );
                }
            }
            let ghost = format!("Drag '{}' within {}", drag.mod_name, drag.category);
            let scale = 0.95f32;
            let char_w = scale * 12.0 * 0.6;
            let max_chars = (((state.width - 44.0) / char_w).floor() as usize).max(16);
            let shown: String = ghost.chars().take(max_chars).collect();
            let ghost_width = shown.chars().count() as f32 * char_w + 20.0;
            let gx = (drag.pointer_x + 12.0)
                .clamp(8.0, (state.width - ghost_width - 8.0).max(8.0));
            let gy = (drag.pointer_y + 18.0).clamp(
                8.0,
                (state.height - 34.0 - 24.0).max(8.0),
            );
            ui.rect(gx - 1.0, gy - 1.0, ghost_width + 2.0, 26.0, [0.38, 0.62, 0.46], screen);
            ui.rect(gx, gy, ghost_width, 24.0, [0.07, 0.11, 0.09], screen);
            ui.text(&shown, gx + 8.0, gy + 6.0, scale, [0.88, 0.98, 0.90], screen);
        }
        if self.mods_tooltip_hovering
            && let Some(until) = self.mods_tooltip_until
            && Instant::now() < until
        {
            let hint_text = format!(
                "Click [x] enable/disable | click name select | drag within category | Ctrl+F search | View: Load Order/Category | Ctrl +/- font {:.0}px",
                self.settings.mods_font_px
            );
            let scale = 0.95f32;
            let char_w = scale * 12.0 * 0.6;
            let max_chars = (((state.width - 44.0) / char_w).floor() as usize).max(16);
            let shown: String = hint_text.chars().take(max_chars).collect();
            let tooltip_width = shown.chars().count() as f32 * char_w + 20.0;
            let tx = (self.cursor.x as f32 + 12.0)
                .clamp(8.0, (state.width - tooltip_width - 8.0).max(8.0));
            let ty = (self.cursor.y as f32 + 18.0).clamp(
                list_top + 4.0,
                (state.height - 34.0 - 24.0).max(list_top + 4.0),
            );
            ui.rect(
                tx - 1.0,
                ty - 1.0,
                tooltip_width + 2.0,
                26.0,
                [0.36, 0.44, 0.54],
                screen,
            );
            ui.rect(tx, ty, tooltip_width, 24.0, [0.07, 0.09, 0.13], screen);
            ui.text(&shown, tx + 8.0, ty + 6.0, scale, [0.93, 0.95, 0.98], screen);
        }
        let status = if self.mods_status.is_empty() { "F5: refresh   Tab: Studio   Ctrl+B: Build Mod   F1: controls" } else { self.mods_status.as_str() };
        let usage = self.nexus_usage_text();
        let stacked = state.width < 720.0;
        let usage_max = if stacked { 60 } else { (((state.width * 0.48) / 6.8).floor() as usize).max(24) };
        let usage_short: String = usage.chars().take(usage_max).collect();
        let reserved = if stacked { 0.0 } else { (usage_short.chars().count() as f32 * 6.9 + 24.0).min(state.width * 0.5) };
        let max_chars = ((state.width - 20.0 - reserved) / 8.0).max(16.0) as usize;
        let status: String = status.chars().take(max_chars).collect();
        ui.text(&status, 10.0, state.height - 22.0, 1.15, [0.65, 0.74, 0.80], screen);
        if stacked {
            ui.text(&usage_short, 10.0, state.height - 42.0, 1.0, [0.58, 0.68, 0.75], screen);
        } else {
            let usage_w = usage_short.chars().count() as f32 * 6.9;
            ui.text(&usage_short, (state.width - usage_w - 12.0).max(10.0), state.height - 22.0, 1.05, [0.58, 0.68, 0.75], screen);
        }
        if let Some(context) = &self.profile_context {
            let profile_name = context.profile_name.clone();
            if let Some((mx, my)) = self.profile_context_origin(state.width, state.height) {
                let width = 200.0;
                let height = 3.0 * MOD_CONTEXT_ITEM_H + 8.0;
                ui.rect(mx, my, width, height, [0.10, 0.12, 0.16], screen);
                ui.rect(mx, my, width, 1.0, [0.34, 0.40, 0.48], screen);
                let title: String = profile_name.chars().take(24).collect();
                ui.text(&title, mx + 10.0, my + 5.0, 1.0, [1.0, 0.88, 0.60], screen);
                let games_y = my + 4.0 + MOD_CONTEXT_ITEM_H;
                let games_hover = (self.cursor.x as f32) >= mx
                    && (self.cursor.x as f32) <= mx + width
                    && (self.cursor.y as f32) >= games_y
                    && (self.cursor.y as f32) < games_y + MOD_CONTEXT_ITEM_H;
                if games_hover {
                    ui.rect(mx + 2.0, games_y, width - 4.0, MOD_CONTEXT_ITEM_H - 1.0, [0.20, 0.26, 0.34], screen);
                }
                ui.text("Manage games...", mx + 12.0, games_y + 5.0, 1.0, [0.82, 0.94, 0.92], screen);
                let row_y = games_y + MOD_CONTEXT_ITEM_H;
                let hovered = (self.cursor.x as f32) >= mx
                    && (self.cursor.x as f32) <= mx + width
                    && (self.cursor.y as f32) >= row_y
                    && (self.cursor.y as f32) < row_y + MOD_CONTEXT_ITEM_H;
                if hovered {
                    ui.rect(mx + 2.0, row_y, width - 4.0, MOD_CONTEXT_ITEM_H - 1.0, [0.20, 0.26, 0.34], screen);
                }
                ui.text("Delete profile...", mx + 12.0, row_y + 5.0, 1.0, [0.95, 0.82, 0.78], screen);
            }
        }
        if let Some(context) = &self.mod_context {
            let mod_id = context.mod_id.clone();
            let rows_list = self.mods_display_rows();
            let record = self
                .mods
                .iter()
                .find(|record| record.id == mod_id)
                .cloned()
                .or_else(|| {
                    rows_list.iter().find_map(|row| match row {
                        ModsRow::Mod { record, .. } if record.id == mod_id => Some((**record).clone()),
                        _ => None,
                    })
                });
            if let Some(record) = record {
                let enabled = self
                    .profiles
                    .get(self.selected_profile)
                    .is_some_and(|profile| profile.mods.iter().any(|id| id == &mod_id));
                if let Some((mx, my)) = self.mod_context_main_origin(state.width, state.height) {
                    let menu_height = 10.0 * MOD_CONTEXT_ITEM_H + 8.0;
                    ui.rect(mx, my, MOD_CONTEXT_W, menu_height, [0.10, 0.12, 0.16], screen);
                    ui.rect(mx, my, MOD_CONTEXT_W, 1.0, [0.34, 0.40, 0.48], screen);
                    let title: String = record.name.chars().take(28).collect();
                    ui.text(&title, mx + 10.0, my + 5.0, 1.0, [1.0, 0.88, 0.60], screen);
                    let fomod_available = record
                        .fomod
                        .as_ref()
                        .and_then(|fomod| fomod.config.as_ref())
                        .is_some();
                    let has_nexus = record.nexus.is_some();
                    let actions = [
                        "Rename mod...",
                        if enabled { "Disable mod" } else { "Enable mod" },
                        "Set category...  >",
                        "Move earlier in load order",
                        "Move later in load order",
                        "Configure FOMOD...",
                        if has_nexus {
                            "Check Nexus update"
                        } else {
                            "Check Nexus update (no Nexus ID)"
                        },
                        if has_nexus {
                            "Open Nexus page"
                        } else {
                            "Open Nexus page (no Nexus ID)"
                        },
                        "Remove mod from store...",
                    ];
                    for (offset, label) in actions.iter().enumerate() {
                        let row_y = my + 4.0 + (offset + 1) as f32 * MOD_CONTEXT_ITEM_H;
                        let hovered = (self.cursor.x as f32) >= mx
                            && (self.cursor.x as f32) <= mx + MOD_CONTEXT_W
                            && (self.cursor.y as f32) >= row_y
                            && (self.cursor.y as f32) < row_y + MOD_CONTEXT_ITEM_H;
                        if hovered {
                            ui.rect(mx + 2.0, row_y, MOD_CONTEXT_W - 4.0, MOD_CONTEXT_ITEM_H - 1.0, [0.20, 0.26, 0.34], screen);
                        }
                        let color = if (offset == 5 && !fomod_available)
                            || ((offset == 6 || offset == 7) && !has_nexus)
                        {
                            [0.45, 0.50, 0.55]
                        } else if offset == 8 {
                            [0.96, 0.80, 0.76]
                        } else if offset == 0 {
                            [0.78, 0.92, 0.98]
                        } else {
                            [0.92, 0.94, 0.96]
                        };
                        ui.text(label, mx + 12.0, row_y + 5.0, 1.0, color, screen);
                    }
                    if context.category_submenu
                        && let Some((sx, sy)) = self.mod_context_sub_origin(state.width, state.height)
                    {
                        let entries = self.mod_category_menu_entries();
                        let sub_height = entries.len() as f32 * MOD_CONTEXT_ITEM_H + 8.0;
                        ui.rect(sx, sy, MOD_CATEGORY_SUB_W, sub_height, [0.10, 0.12, 0.16], screen);
                        ui.rect(sx, sy, MOD_CATEGORY_SUB_W, 1.0, [0.34, 0.40, 0.48], screen);
                        let current = loadorder::category_label_for_game(
                            record.category.as_deref(),
                            self.mods_game(),
                        );
                        for (index, category) in entries.iter().enumerate() {
                            let is_new = index + 1 == entries.len();
                            let row_y = sy + 4.0 + index as f32 * MOD_CONTEXT_ITEM_H;
                            let active = !is_new
                                && if index == 0 {
                                    loadorder::UNCATEGORIZED.eq_ignore_ascii_case(current)
                                } else {
                                    category.eq_ignore_ascii_case(current)
                                };
                            let hovered = (self.cursor.x as f32) >= sx
                                && (self.cursor.x as f32) <= sx + MOD_CATEGORY_SUB_W
                                && (self.cursor.y as f32) >= row_y
                                && (self.cursor.y as f32) < row_y + MOD_CONTEXT_ITEM_H;
                            if hovered || active {
                                ui.rect(
                                    sx + 2.0,
                                    row_y,
                                    MOD_CATEGORY_SUB_W - 4.0,
                                    MOD_CONTEXT_ITEM_H - 1.0,
                                    if hovered { [0.20, 0.26, 0.34] } else { [0.15, 0.18, 0.23] },
                                    screen,
                                );
                            }
                            let label = if is_new {
                                category.clone()
                            } else {
                                format!("{}{}", if active { "* " } else { "  " }, category)
                            };
                            let color = if is_new {
                                [0.72, 0.90, 0.78]
                            } else if active {
                                [1.0, 0.90, 0.58]
                            } else {
                                [0.88, 0.92, 0.95]
                            };
                            ui.text(&label, sx + 8.0, row_y + 5.0, 0.95, color, screen);
                        }
                    }
                }
            }
        }
        self.draw_menu_popup(ui, state, screen);
        ui.font_scale = DIALOG_FONT_SCALE;
        if let Some(confirm) = self.mods_confirm.as_ref() {
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            let width = (state.width - 100.0)
                .clamp(380.0, 560.0)
                .min((state.width - 12.0).max(280.0));
            let height = 140.0;
            let x = (state.width - width) * 0.5;
            let y = (state.height - height) * 0.5;
            ui.rect(x, y, width, height, [0.12, 0.14, 0.18], screen);
            let (title, detail, hint) = match confirm {
                ModsConfirm::Purge => (
                    "Purge deployed files?".to_owned(),
                    "Deployed files for this profile are removed and backups restored.".to_owned(),
                    "ENTER / Y = PURGE        ESC / N = CANCEL",
                ),
                ModsConfirm::RemoveMod(mod_id) => (
                    "Remove mod from the store?".to_owned(),
                    format!("Deletes {mod_id} from the store; must be disabled and undeployed."),
                    "ENTER / Y = REMOVE       ESC / N = CANCEL",
                ),
                ModsConfirm::DeleteProfile(name) => (
                    "Delete profile?".to_owned(),
                    format!("Deletes profile '{name}'; purge it first if it is deployed."),
                    "ENTER / Y = DELETE       ESC / N = CANCEL",
                ),
                ModsConfirm::ExportProfileOverwrite(path) => (
                    "Overwrite profile archive?".to_owned(),
                    format!("Existing file will be replaced: {}", path.display()),
                    "ENTER / Y = OVERWRITE    ESC / N = CANCEL",
                ),
                ModsConfirm::ImportProfileOverwrite(path) => (
                    "Replace existing profile/mods?".to_owned(),
                    format!("Import will overwrite conflicting items from: {}", path.display()),
                    "ENTER / Y = IMPORT       ESC / N = CANCEL",
                ),
                ModsConfirm::ImportMo2Overwrite { instance, .. } => (
                    "Replace existing profile/mods?".to_owned(),
                    format!("MO2 import will overwrite conflicting items from: {}", instance.display()),
                    "ENTER / Y = IMPORT       ESC / N = CANCEL",
                ),
                ModsConfirm::ImportVortexOverwrite { state, .. } => (
                    "Replace existing profile/mods?".to_owned(),
                    format!("Vortex import will overwrite conflicting items from: {}", state.display()),
                    "ENTER / Y = IMPORT       ESC / N = CANCEL",
                ),
            };
            let title_chars = (((width - 32.0) / (1.4 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(10);
            let title_short: String = title.chars().take(title_chars).collect();
            ui.text(&title_short, x + 16.0, y + 14.0, 1.4, [0.96, 0.96, 0.96], screen);
            let detail_chars = (((width - 32.0) / (1.0 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(10);
            let detail_short: String = detail.chars().take(detail_chars).collect();
            ui.text(&detail_short, x + 16.0, y + 46.0, 1.0, [1.0, 0.72, 0.50], screen);
            let hint_chars = (((width - 32.0) / (1.1 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(10);
            let hint_short: String = hint.chars().take(hint_chars).collect();
            ui.text(&hint_short, x + 16.0, y + 92.0, 1.1, [0.85, 0.90, 0.95], screen);
        }
        if self.collections_open {
            let layout = collections_layout(state.width, state.height, self.collection_warning_lines().len());
            let x = layout.x;
            let y = layout.y;
            let width = layout.width;
            let height = layout.height;
            let text_chars = |pixel_width: f32, scale: f32| -> usize {
                ((pixel_width / (scale * DIALOG_FONT_SCALE * 6.3)).floor() as usize).max(4)
            };
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title: String = "Nexus Collections & Downloads"
                .chars()
                .take(text_chars(width - 84.0, 1.4))
                .collect();
            ui.text(&title, x + 16.0, y + 10.0, 1.4, [0.96, 0.96, 0.96], screen);
            ui.logo(x + width - 42.0, y + 6.0, 28.0, 28.0, screen);
            let subtitle: String = "Type or Ctrl+V paste  |  Enter installs  |  Tab optional  |  Esc closes"
                .chars()
                .take(text_chars(width - 32.0, 0.92))
                .collect();
            ui.text(&subtitle, x + 16.0, y + 32.0, 0.92, [0.65, 0.72, 0.80], screen);
            ui.text(
                "INSTALLED COLLECTION (selected profile)",
                x + 16.0,
                y + 56.0,
                1.0,
                [1.0, 0.88, 0.62],
                screen,
            );
            let profile_label = self
                .mods_profile_name()
                .unwrap_or_else(|| "(no profile)".to_owned());
            if let Some(collection) = &self.collections_state {
                let line1 = format!(
                    "{} ({}) r{} -- {} manifest mod(s)",
                    collection.name,
                    collection.slug,
                    collection.revision,
                    collection.manifest.mods.len()
                );
                let line1: String = line1.chars().take(text_chars(width - 32.0, 1.05)).collect();
                ui.text(&line1, x + 16.0, y + 74.0, 1.05, [0.92, 0.95, 0.97], screen);
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_secs())
                    .unwrap_or(0);
                let age_secs = now.saturating_sub(collection.installed_at);
                let age = if age_secs < 3600 {
                    format!("{}m", age_secs / 60)
                } else if age_secs < 86_400 {
                    format!("{}h", age_secs / 3600)
                } else {
                    format!("{}d", age_secs / 86_400)
                };
                let mod_rule_count = collection.manifest.mod_rules.len();
                let plugin_rule_count = collection
                    .manifest
                    .plugin_rules
                    .as_ref()
                    .and_then(|rules| rules.get("plugins").and_then(|v| v.as_array()))
                    .map(|items| items.len())
                    .unwrap_or(0);
                let file_load_order_count = collection.file_load_orders.len();
                let collection_tool_count = collection.collection_tools.len();
                let line2 = format!(
                    "profile '{}' | domain {} | installed {} ago | {} | {} modRule(s), {} pluginRule(s), {} file load order(s), {} INI tweak(s), {} tool(s)",
                    collection.profile,
                    collection.domain,
                    age,
                    collection.slug,
                    mod_rule_count,
                    plugin_rule_count,
                    file_load_order_count,
                    collection.ini_tweaks.len(),
                    collection_tool_count
                );
                let line2: String = line2.chars().take(text_chars(width - 32.0, 0.95)).collect();
                ui.text(&line2, x + 16.0, y + 92.0, 0.95, [0.58, 0.66, 0.74], screen);
            } else {
                let line = format!(
                    "none for profile '{}' -- install a collection below",
                    profile_label
                );
                let line: String = line.chars().take(text_chars(width - 32.0, 1.0)).collect();
                ui.text(&line, x + 16.0, y + 76.0, 1.0, [0.58, 0.66, 0.74], screen);
            }
            ui.text(
                "INSTALL COLLECTION (Nexus slug or URL)",
                x + 16.0,
                y + 116.0,
                1.0,
                [1.0, 0.88, 0.62],
                screen,
            );
            let (fx, fy, fw, fh) = layout.field;
            if self.collections_input_focus {
                ui.rect(
                    fx - 1.0,
                    fy - 1.0,
                    fw + 2.0,
                    fh + 2.0,
                    [0.42, 0.58, 0.72],
                    screen,
                );
            }
            ui.rect(fx, fy, fw, fh, [0.055, 0.07, 0.09], screen);
            let field_chars = text_chars((fw - 10.0).max(20.0), 1.0);
            if self.collections_slug.is_empty() {
                if self.collections_input_focus {
                    ui.text("_", fx + 5.0, fy + 5.0, 1.0, [1.0, 0.94, 0.78], screen);
                }
                let placeholder: String = "(type or Ctrl+V paste a slug / Nexus collection URL)"
                    .chars()
                    .take(field_chars)
                    .collect();
                ui.text(
                    &placeholder,
                    fx + if self.collections_input_focus { 18.0 } else { 5.0 },
                    fy + 5.0,
                    1.0,
                    [0.42, 0.48, 0.55],
                    screen,
                );
            } else {
                let mut shown: String = self
                    .collections_slug
                    .chars()
                    .take(field_chars.saturating_sub(1))
                    .collect();
                shown.push('_');
                ui.text(&shown, fx + 5.0, fy + 5.0, 1.0, [1.0, 0.94, 0.78], screen);
            }
            let (ox, oy, ow, oh) = layout.optional;
            ui.rect(
                ox,
                oy,
                ow,
                oh,
                if self.collections_optional {
                    [0.18, 0.26, 0.22]
                } else {
                    [0.10, 0.13, 0.17]
                },
                screen,
            );
            let optional = format!(
                "[{}] Optional",
                if self.collections_optional { "x" } else { " " }
            );
            let optional: String = optional.chars().take(text_chars(ow - 8.0, 0.9)).collect();
            ui.text(
                &optional,
                ox + 4.0,
                oy + 6.0,
                0.9,
                if self.collections_optional {
                    [0.85, 0.95, 0.88]
                } else {
                    [0.68, 0.75, 0.82]
                },
                screen,
            );
            let (ix, iy, iw, ih) = layout.install;
            ui.rect(
                ix,
                iy,
                iw,
                ih,
                if self.collections_busy {
                    [0.26, 0.22, 0.13]
                } else {
                    [0.14, 0.30, 0.22]
                },
                screen,
            );
            ui.text(
                if self.collections_busy { "..." } else { "Install" },
                ix + if self.collections_busy { 32.0 } else { 16.0 },
                iy + 6.0,
                1.0,
                if self.collections_busy {
                    [0.95, 0.85, 0.55]
                } else {
                    [0.78, 0.96, 0.84]
                },
                screen,
            );
            let message: String = self
                .collections_message
                .chars()
                .take(text_chars(width - 32.0, 0.95))
                .collect();
            let message_color = if self.collections_message.contains("failed")
                || self.collections_message.contains("error")
            {
                [1.0, 0.62, 0.48]
            } else if self.collections_busy {
                [0.95, 0.85, 0.58]
            } else {
                [0.68, 0.84, 0.72]
            };
            ui.text(&message, x + 16.0, y + 166.0, 0.95, message_color, screen);
            if let Some((wx, wy, ww, wh)) = layout.warning_rect {
                let warnings = self.collection_warning_lines();
                ui.rect(wx, wy, ww, wh, [0.22, 0.14, 0.06], screen);
                ui.rect(wx, wy, 3.0, wh, [1.0, 0.72, 0.24], screen);
                let header = format!(
                    "! COLLECTION WARNINGS ({}) - rules from involved mods ignored; remaining/load order applied",
                    warnings.len()
                );
                let header: String =
                    header.chars().take(text_chars(ww - 20.0, 0.92)).collect();
                ui.text(
                    &header,
                    wx + 10.0,
                    wy + 4.0,
                    0.92,
                    [1.0, 0.88, 0.58],
                    screen,
                );
                for (index, warning) in warnings.iter().take(layout.warning_rows).enumerate() {
                    let line = format!("- {warning}");
                    let line: String =
                        line.chars().take(text_chars(ww - 20.0, 0.80)).collect();
                    ui.text(
                        &line,
                        wx + 10.0,
                        wy + 19.0 + index as f32 * 15.0,
                        0.80,
                        [1.0, 0.78, 0.52],
                        screen,
                    );
                }
            }
            ui.text(
                "DOWNLOADS (stored under <data>/downloads)",
                x + 16.0,
                layout.downloads_header_y,
                1.0,
                [1.0, 0.88, 0.62],
                screen,
            );
            let max_scroll = self
                .collections_downloads
                .len()
                .saturating_sub(layout.max_rows);
            let start = self.collections_scroll.min(max_scroll);
            if self.collections_downloads.is_empty() {
                let empty: String = "no downloaded archives yet (collection installs and nxm downloads appear here)"
                    .chars()
                    .take(text_chars(width - 32.0, 0.95))
                    .collect();
                ui.text(&empty, x + 16.0, layout.list_top, 0.95, [0.55, 0.62, 0.68], screen);
            } else {
                for row in 0..layout.max_rows {
                    let index = start + row;
                    let Some(entry) = self.collections_downloads.get(index) else {
                        break;
                    };
                    let row_y = layout.list_top + row as f32 * layout.row_height;
                    let selected = self.collections_selected_download == Some(index);
                    if selected {
                        ui.rect(
                            x + 12.0,
                            row_y - 1.0,
                            width - 24.0,
                            layout.row_height - 2.0,
                            [0.20, 0.26, 0.34],
                            screen,
                        );
                    }
                    let label = format!(
                        "[{:>9}] {}",
                        format_bytes(entry.bytes),
                        entry.relative_path
                    );
                    let label: String = label
                        .chars()
                        .take(text_chars(width - 44.0, 0.95))
                        .collect();
                    ui.text(
                        &label,
                        x + 16.0,
                        row_y + 2.0,
                        0.95,
                        if selected {
                            [1.0, 0.94, 0.74]
                        } else {
                            [0.80, 0.86, 0.90]
                        },
                        screen,
                    );
                }
            }
            let action_labels = if layout.actions[0].2 < 76.0 {
                ["Check", "Import", "Delete", "Refresh", "Tools"]
            } else if layout.actions[0].2 < 100.0 {
                ["Check", "Import", "Delete...", "Refresh", "Tools..."]
            } else {
                [
                    "Check (dry-run)",
                    "Import selected",
                    "Delete selected...",
                    "Refresh",
                    "Tools...",
                ]
            };
            for (index, rect) in layout.actions.iter().enumerate() {
                ui.rect(
                    rect.0,
                    rect.1,
                    rect.2,
                    rect.3,
                    if index == 2 {
                        [0.25, 0.14, 0.14]
                    } else if index == 0 {
                        [0.14, 0.24, 0.30]
                    } else if index == 4 {
                        [0.16, 0.24, 0.19]
                    } else {
                        [0.14, 0.19, 0.25]
                    },
                    screen,
                );
                let label: String = action_labels[index]
                    .chars()
                    .take(text_chars(rect.2 - 12.0, 1.0))
                    .collect();
                ui.text(
                    &label,
                    rect.0 + 6.0,
                    rect.1 + 6.0,
                    1.0,
                    if index == 2 {
                        [0.98, 0.78, 0.74]
                    } else if index == 0 {
                        [0.78, 0.92, 0.98]
                    } else if index == 4 {
                        [0.82, 0.96, 0.86]
                    } else {
                        [0.90, 0.94, 0.97]
                    },
                    screen,
                );
            }
            let footer: String = "type / Ctrl+V paste; click download rows; wheel scrolls; Tools... runs collection executables; Delete confirms"
                .chars()
                .take(text_chars(width - 32.0, 0.9))
                .collect();
            ui.text(
                &footer,
                x + 16.0,
                y + height - 15.0,
                0.9,
                [0.52, 0.60, 0.68],
                screen,
            );
            if let Some(path) = &self.collections_delete_confirm {
                ui.rect(0.0, 0.0, state.width, state.height, [0.02, 0.025, 0.04], screen);
                let confirm_width = (state.width - 110.0)
                    .clamp(360.0, 520.0)
                    .min((state.width - 12.0).max(280.0));
                let confirm_height = 130.0;
                let cx = (state.width - confirm_width) * 0.5;
                let cy = (state.height - confirm_height) * 0.5;
                ui.rect(cx, cy, confirm_width, confirm_height, [0.12, 0.14, 0.18], screen);
                ui.rect(cx, cy, confirm_width, 2.0, [0.35, 0.42, 0.50], screen);
                let title_chars = (((confirm_width - 32.0)
                    / (1.4 * DIALOG_FONT_SCALE * 6.3))
                    .floor() as usize)
                    .max(10);
                let confirm_title: String = "Delete downloaded archive?"
                    .chars()
                    .take(title_chars)
                    .collect();
                ui.text(
                    &confirm_title,
                    cx + 16.0,
                    cy + 14.0,
                    1.4,
                    [0.96, 0.96, 0.96],
                    screen,
                );
                let detail_chars = (((confirm_width - 32.0)
                    / (1.0 * DIALOG_FONT_SCALE * 6.3))
                    .floor() as usize)
                    .max(10);
                let shown: String = Path::new(path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(path)
                    .chars()
                    .take(detail_chars)
                    .collect();
                ui.text(&shown, cx + 16.0, cy + 48.0, 1.0, [1.0, 0.72, 0.50], screen);
                let hint_chars = (((confirm_width - 32.0)
                    / (1.05 * DIALOG_FONT_SCALE * 6.3))
                    .floor() as usize)
                    .max(10);
                let hint: String = "ENTER / Y = DELETE      ESC / N = CANCEL"
                    .chars()
                    .take(hint_chars)
                    .collect();
                ui.text(
                    &hint,
                    cx + 16.0,
                    cy + 88.0,
                    1.05,
                    [0.85, 0.90, 0.95],
                    screen,
                );
            }
        }
        if let Some(dialog) = &self.collection_tools_dialog {
            let layout = collection_tools_layout(state.width, state.height);
            let x = layout.x;
            let y = layout.y;
            let width = layout.width;
            let height = layout.height;
            let text_chars = |pixel_width: f32, scale: f32| -> usize {
                ((pixel_width / (scale * DIALOG_FONT_SCALE * 6.3)).floor() as usize).max(4)
            };
            ui.rect(0.0, 0.0, state.width, state.height, [0.02, 0.025, 0.04], screen);
            ui.rect(x, y, width, height, [0.10, 0.12, 0.16], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title: String = "Collection Tools"
                .chars()
                .take(text_chars(width - 84.0, 1.4))
                .collect();
            ui.text(&title, x + 16.0, y + 10.0, 1.4, [0.96, 0.96, 0.96], screen);
            ui.logo(x + width - 42.0, y + 6.0, 28.0, 28.0, screen);
            let subtitle: String = format!(
                "profile '{}' | Up/Down select | Enter/Run... executes | Esc closes",
                dialog.profile
            )
            .chars()
            .take(text_chars(width - 32.0, 0.92))
            .collect();
            ui.text(&subtitle, x + 16.0, y + 34.0, 0.92, [0.65, 0.72, 0.80], screen);
            let len = dialog.tools.len();
            let max_scroll = len.saturating_sub(layout.max_rows);
            let start = dialog
                .selected
                .saturating_sub(layout.max_rows / 2)
                .min(max_scroll);
            for row in 0..layout.max_rows {
                let index = start + row;
                let Some(tool) = dialog.tools.get(index) else {
                    break;
                };
                let row_y = layout.list_top + row as f32 * layout.row_height;
                let selected = index == dialog.selected;
                if selected {
                    ui.rect(
                        x + 12.0,
                        row_y - 1.0,
                        width - 24.0,
                        layout.row_height - 1.0,
                        [0.20, 0.27, 0.35],
                        screen,
                    );
                }
                let label = format!(
                    "{} {}  [{}]  {}{}",
                    if selected { ">" } else { " " },
                    tool.name,
                    tool.runner,
                    tool.resolved_exe,
                    if tool.exists { "" } else { "  (missing)" }
                );
                let label: String = label
                    .chars()
                    .take(text_chars(width - 40.0, 0.95))
                    .collect();
                ui.text(
                    &label,
                    x + 16.0,
                    row_y + 2.0,
                    0.95,
                    if !tool.exists {
                        [0.98, 0.72, 0.58]
                    } else if selected {
                        [1.0, 0.94, 0.74]
                    } else {
                        [0.82, 0.88, 0.92]
                    },
                    screen,
                );
            }
            if let Some(tool) = dialog.tools.get(dialog.selected) {
                let detail_chars = text_chars(width - 32.0, 0.86);
                let details = [
                    format!("exe: {}", tool.resolved_exe),
                    format!(
                        "args: {}  |  cwd: {}",
                        if tool.args.is_empty() {
                            "(none)".to_owned()
                        } else {
                            tool.args.join(" ")
                        },
                        tool.resolved_cwd
                    ),
                    format!(
                        "runner: {}  |  shell: {}  |  detach: {}  |  onStart: {}  |  env: {}",
                        tool.runner,
                        tool.shell,
                        tool.detach,
                        tool.on_start.as_deref().unwrap_or("(none)"),
                        if tool.env.is_empty() {
                            "(none)".to_owned()
                        } else {
                            tool.env
                                .iter()
                                .map(|(key, value)| format!("{key}={value}"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        }
                    ),
                ];
                for (line_index, detail) in details.iter().enumerate() {
                    let line: String = detail.chars().take(detail_chars).collect();
                    ui.text(
                        &line,
                        x + 16.0,
                        layout.details_top + line_index as f32 * 15.0,
                        0.86,
                        [0.68, 0.76, 0.84],
                        screen,
                    );
                }
            }
            let warnings = dialog.warnings.join(" | ");
            if !warnings.is_empty() {
                let line: String = format!("warning: {warnings}")
                    .chars()
                    .take(text_chars(width - 32.0, 0.80))
                    .collect();
                ui.text(
                    &line,
                    x + 16.0,
                    y + height - 58.0,
                    0.80,
                    [1.0, 0.78, 0.52],
                    screen,
                );
            }
            let message: String = dialog
                .message
                .chars()
                .take(text_chars(width - 32.0, 0.90))
                .collect();
            let message_lower = dialog.message.to_ascii_lowercase();
            let message_color = if message_lower.contains("failed")
                || message_lower.contains("not found")
                || message_lower.contains("unavailable")
            {
                [1.0, 0.62, 0.48]
            } else if dialog.busy || dialog.confirm {
                [0.98, 0.86, 0.56]
            } else {
                [0.68, 0.84, 0.72]
            };
            ui.text(
                &message,
                x + 16.0,
                y + height - 74.0,
                0.90,
                message_color,
                screen,
            );
            let (run_x, run_y, run_w, run_h) = layout.run;
            ui.rect(
                run_x,
                run_y,
                run_w,
                run_h,
                if dialog.busy {
                    [0.25, 0.23, 0.16]
                } else if dialog.confirm {
                    [0.26, 0.20, 0.12]
                } else {
                    [0.14, 0.30, 0.22]
                },
                screen,
            );
            let run_label: String = (if dialog.busy {
                "..."
            } else if dialog.confirm {
                "Confirm run"
            } else {
                "Run..."
            })
            .chars()
            .take(text_chars(run_w - 12.0, 0.95))
            .collect();
            ui.text(
                &run_label,
                run_x + 8.0,
                run_y + 6.0,
                0.95,
                if dialog.busy {
                    [0.95, 0.85, 0.55]
                } else if dialog.confirm {
                    [1.0, 0.88, 0.58]
                } else {
                    [0.78, 0.96, 0.84]
                },
                screen,
            );
            let (cancel_x, cancel_y, cancel_w, cancel_h) = layout.cancel;
            ui.rect(
                cancel_x,
                cancel_y,
                cancel_w,
                cancel_h,
                [0.15, 0.18, 0.23],
                screen,
            );
            let cancel_label: String = "Cancel"
                .chars()
                .take(text_chars(cancel_w - 12.0, 0.95))
                .collect();
            ui.text(
                &cancel_label,
                cancel_x + 8.0,
                cancel_y + 6.0,
                0.95,
                [0.88, 0.92, 0.95],
                screen,
            );
        }
        if let Some(dialog) = &self.fomod_dialog {
            let layout = fomod_layout(state.width, state.height);
            let x = layout.x;
            let y = layout.y;
            let width = layout.width;
            let height = layout.height;
            let text_chars = |pixel_width: f32, scale: f32| -> usize {
                ((pixel_width / (scale * DIALOG_FONT_SCALE * 6.3)).floor() as usize).max(4)
            };
            let rows = fomod_rows(dialog);
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title: String = format!("Configure FOMOD: {}", dialog.module_name)
                .chars()
                .take(text_chars(width - 84.0, 1.4))
                .collect();
            ui.text(&title, x + 16.0, y + 10.0, 1.4, [0.96, 0.96, 0.96], screen);
            ui.logo(x + width - 42.0, y + 6.0, 28.0, 28.0, screen);
            let subtitle: String = format!(
                "mod '{}' -- changes rebuild mod files; deploy the profile afterwards",
                dialog.mod_name
            )
            .chars()
            .take(text_chars(width - 32.0, 0.95))
            .collect();
            ui.text(&subtitle, x + 16.0, y + 34.0, 0.95, [0.65, 0.72, 0.80], screen);
            let hint: String = "Up/Down select option | Space/click toggles | Enter applies | Esc cancels"
                .chars()
                .take(text_chars(width - 32.0, 0.92))
                .collect();
            ui.text(&hint, x + 16.0, y + 54.0, 0.92, [0.62, 0.70, 0.78], screen);
            ui.rect(x + 12.0, layout.list_top - 8.0, width - 24.0, 1.0, [0.24, 0.29, 0.35], screen);
            let max_scroll = rows.len().saturating_sub(layout.max_rows);
            let start = dialog.scroll.min(max_scroll);
            if rows.is_empty() {
                ui.text(
                    "this FOMOD config has no steps/options",
                    x + 16.0,
                    layout.list_top,
                    1.0,
                    [0.58, 0.66, 0.74],
                    screen,
                );
            } else {
                for row_index in 0..layout.max_rows {
                    let index = start + row_index;
                    let Some(row) = rows.get(index) else {
                        break;
                    };
                    let row_y = layout.list_top + row_index as f32 * layout.row_height;
                    match row {
                        FomodRow::Step(label) => {
                            let text: String = label
                                .chars()
                                .take(text_chars(width - 32.0, 1.0))
                                .collect();
                            ui.text(&text, x + 16.0, row_y + 2.0, 1.0, [1.0, 0.88, 0.62], screen);
                        }
                        FomodRow::Group(label) => {
                            let text: String = label
                                .chars()
                                .take(text_chars(width - 32.0, 0.95))
                                .collect();
                            ui.text(&text, x + 24.0, row_y + 2.0, 0.95, [0.62, 0.82, 0.92], screen);
                        }
                        FomodRow::Option {
                            flat,
                            label,
                            selected,
                            toggleable,
                        } => {
                            let cursor = *flat == dialog.cursor;
                            if cursor {
                                ui.rect(
                                    x + 20.0,
                                    row_y - 1.0,
                                    width - 40.0,
                                    layout.row_height - 2.0,
                                    [0.20, 0.26, 0.34],
                                    screen,
                                );
                            }
                            let text: String = label
                                .chars()
                                .take(text_chars(width - 64.0, 1.0))
                                .collect();
                            let color = if !*toggleable {
                                if *selected {
                                    [0.62, 0.72, 0.68]
                                } else {
                                    [0.45, 0.50, 0.55]
                                }
                            } else if cursor {
                                [1.0, 0.95, 0.78]
                            } else if *selected {
                                [0.78, 0.93, 0.82]
                            } else {
                                [0.78, 0.84, 0.88]
                            };
                            ui.text(&text, x + 28.0, row_y + 2.0, 1.0, color, screen);
                        }
                    }
                }
            }
            let total_options = fomod_dialog_options(dialog);
            let selected_count = dialog
                .selected
                .iter()
                .flatten()
                .flatten()
                .filter(|selected| **selected)
                .count();
            let info = if dialog.message.is_empty() {
                format!(
                    "{} of {} option(s) selected | rows {}-{} of {}",
                    selected_count,
                    total_options,
                    if rows.is_empty() { 0 } else { start + 1 },
                    (start + layout.max_rows).min(rows.len()),
                    rows.len()
                )
            } else {
                dialog.message.clone()
            };
            let info: String = info.chars().take(text_chars(width - 32.0, 0.95)).collect();
            ui.text(
                &info,
                x + 16.0,
                y + height - 62.0,
                0.95,
                if dialog.message.is_empty() {
                    [0.60, 0.68, 0.76]
                } else {
                    [1.0, 0.62, 0.48]
                },
                screen,
            );
            let (ax, ay, aw, ah) = layout.apply;
            ui.rect(ax, ay, aw, ah, [0.14, 0.30, 0.22], screen);
            ui.text("Apply", ax + 24.0, ay + 6.0, 1.0, [0.78, 0.96, 0.84], screen);
            let (cx, cy, cw, ch) = layout.cancel;
            ui.rect(cx, cy, cw, ch, [0.16, 0.19, 0.24], screen);
            ui.text("Cancel", cx + 16.0, cy + 6.0, 1.0, [0.88, 0.92, 0.96], screen);
        }
        if let Some(dialog) = &self.nexus_dialog {
            let layout = nexus_layout(state.width, state.height);
            let x = layout.x;
            let y = layout.y;
            let width = layout.width;
            let height = layout.height;
            let text_chars = |pixel_width: f32, scale: f32| -> usize {
                ((pixel_width / (scale * DIALOG_FONT_SCALE * 6.3)).floor() as usize).max(4)
            };
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title: String = "Nexus Download"
                .chars()
                .take(text_chars(width - 84.0, 1.4))
                .collect();
            ui.text(&title, x + 16.0, y + 10.0, 1.4, [0.96, 0.96, 0.96], screen);
            ui.logo(x + width - 42.0, y + 6.0, 28.0, 28.0, screen);
            let profile = self
                .profiles
                .get(self.selected_profile)
                .map(|profile| format!("{} ({})", profile.name, profile.game))
                .unwrap_or_else(|| "(no profile)".to_owned());
            let target: String = format!(
                "Target profile: {profile} -- nxm:// link or Nexus mod page URL; Fetch lists files, Enter downloads"
            )
            .chars()
            .take(text_chars(width - 32.0, 0.92))
            .collect();
            ui.text(&target, x + 16.0, y + 34.0, 0.92, [0.65, 0.72, 0.80], screen);
            let (fx, fy, fw, fh) = layout.field;
            ui.rect(fx, fy, fw, fh, [0.055, 0.07, 0.09], screen);
            let field_chars = text_chars((fw - 10.0).max(20.0), 1.0);
            if dialog.input.is_empty() {
                let placeholder: String =
                    "(nxm:// link or https://www.nexusmods.com/<game>/mods/<id>)"
                        .chars()
                        .take(field_chars)
                        .collect();
                ui.text(&placeholder, fx + 5.0, fy + 5.0, 1.0, [0.42, 0.48, 0.55], screen);
            } else {
                let mut shown: String = dialog
                    .input
                    .chars()
                    .take(field_chars.saturating_sub(1))
                    .collect();
                shown.push('_');
                ui.text(&shown, fx + 5.0, fy + 5.0, 1.0, [1.0, 0.94, 0.78], screen);
            }
            let max_scroll = dialog.files.len().saturating_sub(layout.max_rows);
            let start = dialog.scroll.min(max_scroll);
            if !dialog.files.is_empty() {
                for row in 0..layout.max_rows {
                    let position = start + row;
                    let Some(file) = dialog.files.get(position) else {
                        break;
                    };
                    let row_y = layout.list_top + row as f32 * layout.row_height;
                    let selected = position == dialog.selected;
                    if selected {
                        ui.rect(
                            x + 12.0,
                            row_y - 1.0,
                            width - 24.0,
                            layout.row_height - 2.0,
                            [0.20, 0.26, 0.34],
                            screen,
                        );
                    }
                    let label: String = file
                        .label
                        .chars()
                        .take(text_chars(width - 44.0, 0.96))
                        .collect();
                    ui.text(
                        &label,
                        x + 16.0,
                        row_y + 2.0,
                        0.96,
                        if selected {
                            [1.0, 0.94, 0.74]
                        } else {
                            [0.80, 0.86, 0.90]
                        },
                        screen,
                    );
                }
            }
            let info = if dialog.message.is_empty() {
                "paste link/URL; nxm link downloads directly; mod URL fetches files".to_owned()
            } else {
                dialog.message.clone()
            };
            let info: String = info.chars().take(text_chars(width - 32.0, 0.95)).collect();
            let info_color = if dialog.message.starts_with("Nexus action failed")
                || dialog.message.contains("not set")
            {
                [1.0, 0.68, 0.52]
            } else {
                [0.66, 0.78, 0.86]
            };
            ui.text(&info, x + 16.0, y + height - 64.0, 0.95, info_color, screen);
            let (bx, by, bw, bh) = layout.fetch;
            ui.rect(bx, by, bw, bh, [0.14, 0.24, 0.30], screen);
            ui.text("Fetch", bx + 16.0, by + 6.0, 1.0, [0.80, 0.93, 0.98], screen);
            let (dx, dy, dw, dh) = layout.download;
            ui.rect(dx, dy, dw, dh, [0.14, 0.30, 0.22], screen);
            ui.text("Download", dx + 16.0, dy + 6.0, 1.0, [0.78, 0.96, 0.84], screen);
            let (cx, cy, cw, ch) = layout.cancel;
            ui.rect(cx, cy, cw, ch, [0.16, 0.19, 0.24], screen);
            ui.text("Cancel", cx + 14.0, cy + 6.0, 1.0, [0.88, 0.92, 0.96], screen);
        }
        self.build_archive_layout_dialog_ui(&mut *ui, state, screen);
        ui.font_scale = 1.0;
    }

    fn build_archive_layout_dialog_ui(
        &self,
        ui: &mut UiBuilder,
        state: &WindowState,
        screen: (f32, f32),
    ) {
        let Some(dialog) = &self.layout_dialog else {
            return;
        };
        let layout = archive_layout_dialog_layout(state.width, state.height);
        let x = layout.x;
        let y = layout.y;
        let width = layout.width;
        let height = layout.height;
        let text_chars = |pixel_width: f32, scale: f32| -> usize {
            ((pixel_width / (scale * DIALOG_FONT_SCALE * 6.3)).floor() as usize).max(4)
        };
        ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
        ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
        ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
        let title: String = "Select Data folder in archive"
            .chars()
            .take(text_chars(width - 32.0, 1.4))
            .collect();
        ui.text(&title, x + 16.0, y + 10.0, 1.4, [0.96, 0.96, 0.96], screen);
        let hint: String = "UP/DOWN or click selects  |  ENTER / Install imports with the chosen folder  |  ESC cancels"
            .chars()
            .take(text_chars(width - 32.0, 0.92))
            .collect();
        ui.text(&hint, x + 16.0, y + 32.0, 0.92, [0.65, 0.72, 0.80], screen);
        let archive_name = dialog
            .archive_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| dialog.archive_path.display().to_string());
        let archive_line: String = format!(
            "Archive: {} ({})  - multiple candidate Data folders; choose the folder whose contents are your Data directory",
            archive_name, dialog.report.archive_kind
        )
        .chars()
        .take(text_chars(width - 32.0, 0.95))
        .collect();
        ui.text(&archive_line, x + 16.0, y + 54.0, 0.95, [0.88, 0.78, 0.52], screen);
        if !dialog.message.is_empty() {
            let message: String = dialog
                .message
                .chars()
                .take(text_chars(width - 32.0, 0.92))
                .collect();
            ui.text(&message, x + 16.0, y + 76.0, 0.92, [1.0, 0.62, 0.48], screen);
        }
        let list_top = layout.list_top;
        let start = dialog.scroll;
        for row in 0..layout.max_rows {
            let index = start + row;
            let Some(candidate) = dialog.report.candidates.get(index) else {
                break;
            };
            let row_y = list_top + row as f32 * layout.row_height;
            let selected = index == dialog.selected;
            if selected {
                ui.rect(
                    x + 12.0,
                    row_y - 1.0,
                    width - 24.0,
                    layout.row_height - 2.0,
                    [0.20, 0.26, 0.34],
                    screen,
                );
            }
            let path_label = if candidate.path.is_empty() {
                "(archive root)".to_owned()
            } else {
                candidate.path.clone()
            };
            let line1 = format!(
                "{}{}",
                if candidate.recommended { "[recommended] " } else { "" },
                path_label
            );
            let line1: String = line1.chars().take(text_chars(width - 44.0, 1.0)).collect();
            ui.text(
                &line1,
                x + 18.0,
                row_y + 2.0,
                1.0,
                if selected {
                    [1.0, 0.95, 0.78]
                } else if candidate.recommended {
                    [0.75, 0.94, 0.80]
                } else {
                    [0.90, 0.94, 0.97]
                },
                screen,
            );
            let indicators = if candidate.indicators.is_empty() {
                "no standard data markers".to_owned()
            } else {
                candidate.indicators.join(", ")
            };
            let line2 = format!(
                "{} file(s)  |  {}{}{}",
                candidate.files,
                indicators,
                if candidate.has_fomod { "  |  +fomod" } else { "" },
                if candidate.mixed_data_root {
                    "  |  mixed Data + game root"
                } else {
                    ""
                }
            );
            let line2: String = line2.chars().take(text_chars(width - 44.0, 0.82)).collect();
            ui.text(&line2, x + 18.0, row_y + 19.0, 0.82, [0.64, 0.72, 0.80], screen);
        }
        let (ix, iy, iw, ih) = layout.install;
        ui.rect(ix, iy, iw, ih, [0.14, 0.30, 0.22], screen);
        ui.text("Install", ix + 16.0, iy + 6.0, 1.0, [0.78, 0.96, 0.84], screen);
        let (cx, cy, cw, ch) = layout.cancel;
        ui.rect(cx, cy, cw, ch, [0.16, 0.19, 0.24], screen);
        ui.text("Cancel", cx + 12.0, cy + 6.0, 1.0, [0.88, 0.92, 0.96], screen);
    }

    fn build_materials_workspace_ui(
        &self,
        ui: &mut UiBuilder,
        state: &WindowState,
        screen: (f32, f32),
    ) {
        let layout = material_dialog_layout(state.width, state.height);
        let bg = [0.04, 0.05, 0.07];
        if self.material_dialog.is_some() {
            let (px, py, pw, ph) = layout.preview_rect;
            ui.rect(0.0, 0.0, state.width, py, bg, screen);
            ui.rect(0.0, py + ph, state.width, (state.height - (py + ph)).max(0.0), bg, screen);
            ui.rect(0.0, py, px, ph, bg, screen);
            ui.rect(px + pw, py, (state.width - (px + pw)).max(0.0), ph, bg, screen);
            let border = [0.36, 0.43, 0.52];
            ui.rect(px - 1.0, py - 1.0, pw + 2.0, 1.0, border, screen);
            ui.rect(px - 1.0, py + ph, pw + 2.0, 1.0, border, screen);
            ui.rect(px - 1.0, py, 1.0, ph, border, screen);
            ui.rect(px + pw, py, 1.0, ph, border, screen);
        } else {
            ui.rect(0.0, 0.0, state.width, state.height, bg, screen);
        }
        self.draw_topbar(ui, state, screen, "Pick slot + material", "");
        ui.text(
            "Materials",
            WORKSPACE_TITLE_X,
            6.0,
            1.25,
            [0.85, 0.90, 0.94],
            screen,
        );
        let fit = |text: &str, width: f32, scale: f32| -> String {
            let max_chars = ((width / (scale * 7.5)).floor() as usize).max(4);
            text.chars().take(max_chars).collect()
        };
        let Some(dialog) = &self.material_dialog else {
            ui.rect(
                14.0,
                MENU_HEIGHT + 10.0,
                (state.width - 28.0).max(200.0),
                (state.height - MENU_HEIGHT - 20.0).max(120.0),
                [0.07, 0.085, 0.11],
                screen,
            );
            let lines = [
                "No target selected yet.",
                "",
                "1. Go to Mods, select an outfit or weapon mod and click the toolbar button Materials...",
                "2. Or open an outfit in Studio and choose File > Material Swap... (Ctrl+M).",
                "",
                "The swap runs in this separate Materials tab and never changes the Studio preview.",
                "Pick a slot, click a material to preview + assign it, then press APPLY & INSTALL.",
            ];
            let mut y = MENU_HEIGHT + 28.0;
            for (index, line) in lines.iter().enumerate() {
                let text = fit(line, state.width - 60.0, if index == 0 { 1.15 } else { 1.0 });
                ui.text(
                    &text,
                    28.0,
                    y,
                    if index == 0 { 1.15 } else { 1.0 },
                    if index == 0 { [1.0, 0.92, 0.66] } else { [0.72, 0.80, 0.88] },
                    screen,
                );
                y += if index == 0 { 28.0 } else { 22.0 };
            }
            return;
        };
        let header = format!("Material Swap - {}", dialog.target_label);
        ui.text(
            &fit(&header, layout.width, 1.15),
            layout.x,
            MENU_HEIGHT + 6.0,
            1.15,
            [1.0, 0.95, 0.80],
            screen,
        );
        let subtitle = if dialog.message.is_empty() {
            "Click a slot (1), then click a material (2) to assign + preview. Tab/arrows navigate; Enter assigns; E = existing ARMO override; Esc clears; Apply installs a new mod."
                .to_owned()
        } else {
            dialog.message.clone()
        };
        ui.text(
            &fit(&subtitle, layout.width, 0.86),
            layout.x,
            MENU_HEIGHT + 25.0,
            0.86,
            if dialog.message.is_empty() {
                [0.56, 0.64, 0.72]
            } else if dialog.message.contains("installed") {
                [0.62, 0.94, 0.70]
            } else {
                [1.0, 0.72, 0.50]
            },
            screen,
        );
        let (px, py, pw, ph) = layout.preview_rect;
        let preview_label = if dialog.studio_target {
            "LIVE 3D PREVIEW - Studio outfit + mannequin"
        } else {
            "LIVE 3D PREVIEW - target NIF"
        };
        ui.text(
            &fit(preview_label, pw, 0.90),
            px,
            py - 19.0,
            0.90,
            [0.94, 0.86, 0.58],
            screen,
        );
        let _ = ph;

        let (sx, sy, sw, sh) = layout.slots_rect;
        let slots_header = format!("1. SLOT ({}) - choose part to recolour", dialog.slots.len());
        ui.text(
            &fit(&slots_header, sw, 0.94),
            sx,
            sy - 19.0,
            0.94,
            if dialog.focus == MaterialFocus::Slots {
                [1.0, 0.92, 0.66]
            } else {
                [0.78, 0.84, 0.90]
            },
            screen,
        );
        ui.rect(sx, sy, sw, sh, [0.065, 0.08, 0.105], screen);
        if dialog.focus == MaterialFocus::Slots || dialog.focus == MaterialFocus::Library {
            ui.rect(sx, sy, sw, 1.0, [0.36, 0.46, 0.58], screen);
        }
        for row in 0..layout.slots_rows {
            let index = dialog.slot_scroll + row;
            let Some(slot) = dialog.slots.get(index) else {
                break;
            };
            let row_y = sy + row as f32 * MATERIAL_ROW_H;
            let selected = index == dialog.selected_slot;
            if selected {
                ui.rect(sx + 2.0, row_y + 1.0, sw - 4.0, MATERIAL_ROW_H - 2.0, [0.18, 0.24, 0.33], screen);
                ui.rect(sx + 2.0, row_y + 1.0, 3.0, MATERIAL_ROW_H - 2.0, [0.62, 0.86, 1.0], screen);
            }
            draw_material_swatch(ui, sx + 8.0, row_y + 11.0, 26.0, &slot.swatch, screen);
            ui.text(">", sx + 37.0, row_y + 15.0, 0.90, [0.65, 0.72, 0.80], screen);
            let replacement_grid = slot.replacement.and_then(|library_index| {
                let entry = dialog.library.get(library_index)?;
                let key = format!("{}|{}", entry.data_path, entry.source_label);
                dialog.library_swatches.get(&key)
            });
            if let Some(grid) = replacement_grid {
                draw_material_swatch(ui, sx + 50.0, row_y + 11.0, 26.0, grid, screen);
            } else {
                ui.rect(sx + 49.0, row_y + 10.0, 28.0, 28.0, [0.25, 0.30, 0.36], screen);
                ui.rect(sx + 50.0, row_y + 11.0, 26.0, 26.0, [0.09, 0.11, 0.14], screen);
            }
            let shape_label = fit(&slot.shapes.join(", "), sw - 88.0, 0.94);
            ui.text(&shape_label, sx + 82.0, row_y + 3.0, 0.94, [1.0, 0.96, 0.84], screen);
            let material_label = if slot.normalized_material.is_some() || !slot.material.is_empty() {
                slot.normalized_material.clone().unwrap_or_else(|| slot.material.clone())
            } else {
                "(no material; NIF textures only)".to_owned()
            };
            ui.text(
                &fit(&material_label, sw - 88.0, 0.78),
                sx + 82.0,
                row_y + 17.0,
                0.78,
                [0.62, 0.72, 0.82],
                screen,
            );
            let replacement_label = match slot.replacement.and_then(|lib| dialog.library.get(lib)) {
                Some(entry) => format!("-> {} ({})", entry.name, entry.source_label),
                None => "-> click a material on the right".to_owned(),
            };
            ui.text(
                &fit(&replacement_label, sw - 88.0, 0.80),
                sx + 82.0,
                row_y + 30.0,
                0.80,
                if slot.replacement.is_some() {
                    [0.62, 0.94, 0.70]
                } else {
                    [0.52, 0.58, 0.65]
                },
                screen,
            );
        }

        let (fx, fy, fw, fh) = layout.filter_rect;
        let lib_header = format!(
            "2. MATERIALS ({} / {}) - click = assign + preview",
            dialog.filtered.len(),
            dialog.library.len()
        );
        ui.text(
            &fit(&lib_header, fw, 0.94),
            fx,
            fy - 19.0,
            0.94,
            if dialog.focus == MaterialFocus::Library || dialog.focus == MaterialFocus::Filter {
                [1.0, 0.92, 0.66]
            } else {
                [0.78, 0.84, 0.90]
            },
            screen,
        );
        ui.rect(fx, fy, fw, fh, [0.055, 0.07, 0.09], screen);
        if dialog.focus == MaterialFocus::Filter {
            ui.rect(fx, fy, fw, 1.5, [0.42, 0.68, 0.92], screen);
            ui.rect(fx, fy + fh - 1.5, fw, 1.5, [0.42, 0.68, 0.92], screen);
        }
        let filter_text = if dialog.filter.is_empty() {
            if dialog.focus == MaterialFocus::Filter {
                "Filter materials... _".to_owned()
            } else {
                "Filter materials... (Tab here, type to filter)".to_owned()
            }
        } else {
            format!(
                "Filter: {}{}",
                dialog.filter,
                if dialog.focus == MaterialFocus::Filter { "_" } else { "" }
            )
        };
        ui.text(
            &fit(&filter_text, fw - 14.0, 0.90),
            fx + 7.0,
            fy + 5.0,
            0.90,
            if dialog.focus == MaterialFocus::Filter || !dialog.filter.is_empty() {
                [1.0, 0.94, 0.78]
            } else {
                [0.48, 0.56, 0.65]
            },
            screen,
        );

        let (lx, ly, lw, lh) = layout.library_rect;
        ui.rect(lx, ly, lw, lh, [0.065, 0.08, 0.105], screen);
        if dialog.focus == MaterialFocus::Library {
            ui.rect(lx, ly, lw, 1.0, [0.36, 0.46, 0.58], screen);
        }
        if dialog.filtered.is_empty() {
            let empty = if dialog.library.is_empty() {
                "no materials scanned"
            } else {
                "no materials match filter"
            };
            ui.text(empty, lx + 10.0, ly + 10.0, 0.94, [1.0, 0.72, 0.52], screen);
        }
        let selected_replacement = dialog
            .slots
            .get(dialog.selected_slot)
            .and_then(|slot| slot.replacement);
        for row in 0..layout.library_rows {
            let position = dialog.library_scroll + row;
            let Some(&library_index) = dialog.filtered.get(position) else {
                break;
            };
            let Some(entry) = dialog.library.get(library_index) else {
                continue;
            };
            let row_y = ly + row as f32 * MATERIAL_ROW_H;
            let selected = dialog.selected_material == Some(library_index);
            let assigned = selected_replacement == Some(library_index);
            if selected {
                ui.rect(lx + 2.0, row_y + 1.0, lw - 4.0, MATERIAL_ROW_H - 2.0, [0.18, 0.24, 0.33], screen);
                ui.rect(lx + 2.0, row_y + 1.0, 3.0, MATERIAL_ROW_H - 2.0, [0.62, 0.86, 1.0], screen);
            } else if assigned {
                ui.rect(lx + 2.0, row_y + 1.0, lw - 4.0, MATERIAL_ROW_H - 2.0, [0.12, 0.20, 0.15], screen);
            }
            let key = format!("{}|{}", entry.data_path, entry.source_label);
            let fallback = materials::fallback_swatch(&entry.data_path);
            let swatch = dialog.library_swatches.get(&key).unwrap_or(&fallback);
            draw_material_swatch(ui, lx + 8.0, row_y + 7.0, 34.0, swatch, screen);
            let name = if assigned {
                format!("{}  [selected]", entry.name)
            } else {
                entry.name.clone()
            };
            ui.text(
                &fit(&name, lw - 56.0, 0.94),
                lx + 48.0,
                row_y + 4.0,
                0.94,
                if assigned { [0.66, 0.96, 0.72] } else { [0.94, 0.96, 0.98] },
                screen,
            );
            let diffuse_name = entry
                .diffuse
                .as_deref()
                .and_then(|path| path.rsplit('/').next())
                .unwrap_or("(no diffuse texture)");
            let detail = format!("{}  |  {}", entry.source_label, diffuse_name);
            ui.text(
                &fit(&detail, lw - 56.0, 0.76),
                lx + 48.0,
                row_y + 18.0,
                0.76,
                [0.62, 0.70, 0.78],
                screen,
            );
            let format_label = if entry.format == "json" {
                "JSON".to_owned()
            } else {
                entry.format.to_ascii_uppercase()
            };
            let format_line = format!(
                "{}  |  {}  |  {} tex",
                format_label,
                entry.data_path,
                entry.textures.len()
            );
            ui.text(
                &fit(&format_line, lw - 56.0, 0.74),
                lx + 48.0,
                row_y + 31.0,
                0.74,
                [0.48, 0.55, 0.62],
                screen,
            );
        }

        let assigned_count = dialog
            .slots
            .iter()
            .filter(|slot| slot.replacement.is_some())
            .count();
        let mode_text = if dialog.workbench_mode {
            if let Some(armor) = &dialog.override_armor {
                format!(
                    "workbench skin override {} ({})",
                    armor
                        .source_plugin
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("ARMO"),
                    armor
                        .form_id
                        .map(|id| format!("0x{id:08X}"))
                        .or_else(|| armor.editor_id.clone())
                        .unwrap_or_else(|| "single ARMO".to_owned())
                )
            } else {
                "workbench skin (MSWP/OMOD plugin)".to_owned()
            }
        } else {
            "static NIF swap".to_owned()
        };
        let summary = format!(
            "New mod: '{}'  |  {}  |  category: {}  |  slots: {}/{} assigned",
            dialog.mod_base_name,
            mode_text,
            dialog.category,
            assigned_count,
            dialog.slots.len()
        );
        ui.text(
            &fit(&summary, layout.width, 0.82),
            layout.x,
            state.height - 55.0,
            0.82,
            [0.62, 0.72, 0.82],
            screen,
        );
        let (tx, ty, tw, th) = layout.toggle_rect;
        ui.rect(
            tx,
            ty,
            tw,
            th,
            if dialog.focus == MaterialFocus::InstallToggle {
                [0.20, 0.27, 0.35]
            } else if dialog.enable_in_profile {
                [0.13, 0.22, 0.23]
            } else {
                [0.11, 0.13, 0.17]
            },
            screen,
        );
        let toggle_text = match (&dialog.install_profile, dialog.enable_in_profile) {
            (Some(profile), true) => format!("[x] Enable in {profile}"),
            (Some(profile), false) => format!("[ ] Install only (not in {profile})"),
            (None, _) => "Install only (no FO4 profile)".to_owned(),
        };
        ui.text(
            &fit(&toggle_text, tw - 14.0, 0.82),
            tx + 7.0,
            ty + 6.0,
            0.82,
            if dialog.enable_in_profile {
                [0.76, 0.94, 0.80]
            } else {
                [0.66, 0.72, 0.78]
            },
            screen,
        );
        let (wx, wy, ww, wh) = layout.workbench_rect;
        ui.rect(
            wx,
            wy,
            ww,
            wh,
            if dialog.focus == MaterialFocus::WorkbenchToggle {
                [0.24, 0.30, 0.30]
            } else if dialog.workbench_mode {
                [0.20, 0.30, 0.18]
            } else {
                [0.11, 0.13, 0.17]
            },
            screen,
        );
        let workbench_text = if dialog.workbench_mode {
            "[x] Workbench skin"
        } else {
            "[ ] Static NIF / Workbench skin"
        };
        ui.text(
            &fit(workbench_text, ww - 14.0, 0.82),
            wx + 7.0,
            wy + 6.0,
            0.82,
            if dialog.workbench_mode {
                [0.86, 0.92, 0.62]
            } else {
                [0.66, 0.72, 0.78]
            },
            screen,
        );

        let any_assigned = dialog.slots.iter().any(|slot| slot.replacement.is_some());
        let (ax, ay, aw, ah) = layout.apply_rect;
        ui.rect(
            ax,
            ay,
            aw,
            ah,
            if !any_assigned {
                [0.10, 0.13, 0.15]
            } else if dialog.focus == MaterialFocus::Apply {
                [0.26, 0.48, 0.34]
            } else {
                [0.16, 0.36, 0.24]
            },
            screen,
        );
        ui.text(
            "APPLY & INSTALL",
            ax + 12.0,
            ay + 6.0,
            0.92,
            if any_assigned {
                [0.86, 0.98, 0.88]
            } else {
                [0.44, 0.50, 0.52]
            },
            screen,
        );
        let (cx, cy, cw, ch) = layout.cancel_rect;
        ui.rect(
            cx,
            cy,
            cw,
            ch,
            if dialog.focus == MaterialFocus::Cancel {
                [0.22, 0.25, 0.31]
            } else {
                [0.16, 0.19, 0.24]
            },
            screen,
        );
        ui.text("CLEAR", cx + 16.0, cy + 6.0, 0.92, [0.88, 0.92, 0.96], screen);
    }

    fn build_ui(&self, state: &WindowState) -> Vec<UiVertex> {
        let mut ui = UiBuilder::new(&self.font);
        let screen = (state.width, state.height);
        if self.workspace == Workspace::Mods {
            self.build_mods_ui(&mut ui, state, screen);
            self.build_common_dialogs(&mut ui, state, screen);
            self.draw_dialog_close_button(&mut ui, state, screen);
            return ui.vertices;
        }
        if self.workspace == Workspace::Materials {
            self.build_materials_workspace_ui(&mut ui, state, screen);
            self.build_common_dialogs(&mut ui, state, screen);
            self.draw_dialog_close_button(&mut ui, state, screen);
            return ui.vertices;
        }
        if self.workspace == Workspace::Records {
            self.build_records_workspace_ui(&mut ui, state, screen);
            self.build_common_dialogs(&mut ui, state, screen);
            self.draw_override_dialog_ui(&mut ui, state, screen);
            self.draw_dialog_close_button(&mut ui, state, screen);
            return ui.vertices;
        }
        let count = self.session.slider_count();
        let list_top = if self.mode == Mode::Edit { EDIT_LIST_TOP } else { LIST_TOP };
        let visible = ((state.height - list_top - 8.0) / ROW_HEIGHT).floor().max(1.0) as usize;
        ui.rect(0.0, 0.0, self.studio_sidebar_width(), state.height, [0.07, 0.08, 0.10], screen);
        ui.rect(self.studio_sidebar_width() - 2.0, 0.0, 2.0, state.height, [0.22, 0.26, 0.32], screen);
        ui.rect(0.0, 0.0, state.width, MENU_HEIGHT, [0.075, 0.085, 0.11], screen);
        ui.rect(0.0, MENU_HEIGHT - 1.0, state.width, 1.0, [0.22, 0.26, 0.32], screen);
        self.draw_topbar(&mut ui, state, screen, "RMB: hide layers", "RMB: layers");
        if self.workspace == Workspace::Studio {
            let (bx, by, bw, bh) = self.studio_load_body_button_rect();
            let hovered = self.studio_load_body_button_hit(self.cursor.x as f32, self.cursor.y as f32);
            ui.rect(
                bx,
                by,
                bw,
                bh,
                if hovered { [0.20, 0.34, 0.46] } else { [0.14, 0.24, 0.34] },
                screen,
            );
            let label = ui.fit_text("LOAD BODY / SET...", bw - 16.0, 1.0);
            ui.text(&label, bx + 8.0, by + 5.0, 1.0, [0.86, 0.95, 1.0], screen);
        }
        let dirty_mark = if self.edit_dirty { " *" } else { "" };
        let outfit_title = ui.fit_text(
            &format!("{}{}", self.session.set().name, dirty_mark),
            (state.width - self.studio_sidebar_width() - 48.0).max(80.0),
            1.45,
        );
        let outfit_width = ui.text_width(&outfit_title, 1.45);
        let outfit_x = (self.studio_sidebar_width()
            + (state.width - self.studio_sidebar_width() - outfit_width) * 0.5)
            .max(self.studio_sidebar_width() + 12.0);
        ui.text(
            &outfit_title,
            outfit_x,
            TITLE_Y,
            1.45,
            if self.edit_dirty {
                [1.0, 0.88, 0.62]
            } else {
                [0.93, 0.96, 0.98]
            },
            screen,
        );
        let sidebar_expanded = self.studio_sidebar_expanded();
        if sidebar_expanded {
        if self.mode == Mode::Edit {
            let shapes = &self.session.set().shapes;
            let title = format!(
                "EDIT {}  {}/{}",
                self.edit_tool.label(),
                self.selected_shape_index().map(|i| i + 1).unwrap_or(0),
                shapes.len()
            );
            ui.text(&title, 10.0, TITLE_Y, 1.4, [0.95, 0.95, 0.95], screen);
            let sub = if matches!(self.edit_tool, EditTool::Brush | EditTool::Lasso) {
                format!(
                    "SEL {}  RAD {:.0} [ ]  A ALL  C CLEAR",
                    self.edit_selection.len(),
                    self.brush_radius
                )
            } else {
                format!(
                    "SEL {} verts  A ALL  C CLEAR  +/- NUDGE",
                    self.edit_selection.len()
                )
            };
            ui.text(&sub, 10.0, SUBTITLE_Y, 1.1, [0.95, 0.72, 0.58], screen);
            let tools = [
                (Some(EditTool::Select), "SELECT"),
                (Some(EditTool::Move), "MOVE"),
                (Some(EditTool::Inflate), "INFLATE"),
                (Some(EditTool::Deflate), "DEFLATE"),
                (Some(EditTool::Smooth), "SMOOTH"),
                (Some(EditTool::Lasso), "LASSO"),
                (Some(EditTool::Brush), "BRUSH"),
                (Some(EditTool::Flatten), "FLATTEN"),
                (Some(EditTool::Pinch), "PINCH"),
                (None, "DELETE"),
                (None, "CONFORM"),
            ];
            let pad = 4.0f32;
            let gap = 3.0f32;
            let button_width = (STUDIO_SIDEBAR_WIDTH
                - pad * 2.0
                - gap * (EDIT_TOOL_COLS as f32 - 1.0))
                / EDIT_TOOL_COLS as f32;
            for (index, (tool, label)) in tools.iter().enumerate() {
                let row = index / EDIT_TOOL_COLS;
                let col = index % EDIT_TOOL_COLS;
                let x = pad + col as f32 * (button_width + gap);
                let y = EDIT_TOOLS_Y + row as f32 * (EDIT_TOOL_HEIGHT + EDIT_TOOL_GAP);
                let active = tool.is_some_and(|tool| self.edit_tool == tool);
                ui.rect(
                    x,
                    y,
                    button_width,
                    EDIT_TOOL_HEIGHT,
                    if active { [0.24, 0.34, 0.42] } else { [0.12, 0.14, 0.18] },
                    screen,
                );
                let scale = 0.86;
                let text = ui.fit_text(label, button_width - 4.0, scale);
                let text_width = ui.text_width(&text, scale);
                ui.text(
                    &text,
                    x + ((button_width - text_width) * 0.5).max(2.0),
                    y + 6.0,
                    scale,
                    if active { [1.0, 0.95, 0.75] } else { [0.82, 0.86, 0.91] },
                    screen,
                );
            }
            for row in 0..visible {
                let index = self.scroll + row;
                if index >= shapes.len() {
                    break;
                }
                let y = list_top + row as f32 * ROW_HEIGHT;
                let selected = shapes[index].name.eq_ignore_ascii_case(&self.edit_shape);
                if selected {
                    ui.rect(4.0, y - 2.0, STUDIO_SIDEBAR_WIDTH - 10.0, ROW_HEIGHT - 4.0, [0.20, 0.17, 0.12], screen);
                }
                let label: String = shapes[index].name.chars().take(30).collect();
                ui.text(
                    &label,
                    10.0,
                    y + 5.0,
                    1.4,
                    if selected { [1.0, 0.9, 0.8] } else { [0.8, 0.8, 0.82] },
                    screen,
                );
            }
        } else if self.mode == Mode::Weights {
            let bone_count = self.editor.as_ref().map(|e| e.bones().len()).unwrap_or(0);
            let title = format!("WEIGHTS  {}/{}", self.paint_bone + 1, bone_count);
            ui.text(&title, 10.0, TITLE_Y, 1.4, [0.95, 0.95, 0.95], screen);
            let sub = format!(
                "MODE {}  STR {:.2}  RAD {:.0}  ARROWS/[] ADJ  M MODE  S SAVE  TAB",
                self.paint_mode, self.brush_strength, self.brush_radius
            );
            ui.text(&sub, 10.0, SUBTITLE_Y, 1.1, [0.95, 0.72, 0.58], screen);
            let bones = self.editor.as_ref().map(|e| e.bones().to_vec()).unwrap_or_default();
            for row in 0..visible {
                let index = self.scroll + row;
                if index >= bones.len() {
                    break;
                }
                let y = LIST_TOP + row as f32 * ROW_HEIGHT;
                if index == self.paint_bone {
                    ui.rect(4.0, y - 2.0, STUDIO_SIDEBAR_WIDTH - 10.0, ROW_HEIGHT - 4.0, [0.24, 0.14, 0.12], screen);
                }
                let label: String = bones[index].chars().take(30).collect();
                ui.text(
                    &label,
                    10.0,
                    y + 5.0,
                    1.4,
                    if index == self.paint_bone { [1.0, 0.9, 0.8] } else { [0.8, 0.8, 0.82] },
                    screen,
                );
            }
        } else if count == 0 {
            let empty_outfit = self.session.set().shapes.is_empty();
            if empty_outfit {
                ui.text("EMPTY OUTFIT", 10.0, TITLE_Y, 1.4, [0.95, 0.95, 0.95], screen);
                ui.text(
                    "EMPTY - File > Import Clothing... (Ctrl+I)",
                    10.0,
                    SUBTITLE_Y,
                    0.95,
                    [1.0, 0.86, 0.55],
                    screen,
                );
                let hint_lines = [
                    "New empty outfit project",
                    "File > Import Clothing... adds a piece",
                    "or paste a .nif path in the import dialog",
                    "TAB: Edit mode once a piece is imported",
                    "F1: help",
                ];
                for (index, line) in hint_lines.iter().enumerate() {
                    let text: String = line.chars().take(44).collect();
                    ui.text(
                        &text,
                        10.0,
                        LIST_TOP + index as f32 * 22.0,
                        1.0,
                        if index == 0 { [0.82, 0.88, 0.94] } else { [0.65, 0.72, 0.80] },
                        screen,
                    );
                }
            } else {
                ui.text("STATIC OUTFIT", 10.0, TITLE_Y, 1.4, [0.95, 0.95, 0.95], screen);
                ui.text(
                    "STATIC - no sliders; TAB: Edit  F1: help",
                    10.0,
                    SUBTITLE_Y,
                    0.95,
                    [1.0, 0.86, 0.55],
                    screen,
                );
                let hint_lines = [
                    "No BodySlide slider data for this outfit",
                    "TAB: Edit mode to sculpt/delete/conform",
                    "Import Clothing... appends more pieces",
                    "Build Mod... packages this static outfit",
                ];
                for (index, line) in hint_lines.iter().enumerate() {
                    let text: String = line.chars().take(44).collect();
                    ui.text(
                        &text,
                        10.0,
                        LIST_TOP + index as f32 * 22.0,
                        1.0,
                        if index == 0 { [0.82, 0.88, 0.94] } else { [0.65, 0.72, 0.80] },
                        screen,
                    );
                }
            }
        } else {
            let title = format!("SLIDER MODE  {}/{}", self.selected + 1, count);
            ui.text(&title, 10.0, TITLE_Y, 1.45, [0.95, 0.95, 0.95], screen);
            let variant = if self.session.set().gen_weights {
                if self.small_mode { " SMALL" } else { " BIG" }
            } else {
                ""
            };
            let sub = format!(
                "VALUE {:.0}%{}  UP/DN  DRAG TRACK  TAB EDIT  R RESET",
                self.current_value(self.selected), variant
            );
            ui.text(&sub, 10.0, SUBTITLE_Y, 1.1, [0.65, 0.72, 0.78], screen);
            let (px, py, pw, ph) = self.studio_preset_button_rect();
            let hovered = self.studio_preset_button_hit(self.cursor.x as f32, self.cursor.y as f32);
            ui.rect(
                px,
                py,
                pw,
                ph,
                if hovered { [0.20, 0.27, 0.36] } else { [0.12, 0.15, 0.20] },
                screen,
            );
            ui.rect(px, py, 2.0, ph, [0.35, 0.58, 0.74], screen);
            let hint = "P next  L load";
            let hint_scale = 0.88;
            let hint_width = ui.text_width(hint, hint_scale);
            let hint_x = px + pw - 7.0 - hint_width;
            ui.text(hint, hint_x, py + 4.0, hint_scale, [0.68, 0.80, 0.90], screen);
            let preset_raw = match self.preset_index.and_then(|index| {
                self.presets
                    .get(index)
                    .map(|preset| (index, preset))
            }) {
                Some((index, preset)) => format!(
                    "PRESET {}/{}: {}",
                    index + 1,
                    self.presets.len(),
                    preset.name
                ),
                None => {
                    if self.presets.is_empty() {
                        "PRESET: defaults (none loaded)".to_owned()
                    } else {
                        format!("PRESET: defaults ({} loaded)", self.presets.len())
                    }
                }
            };
            let label_width = (hint_x - 8.0 - (px + 8.0)).max(40.0);
            let preset_label = ui.fit_text(&preset_raw, label_width, 0.92);
            ui.text(
                &preset_label,
                px + 8.0,
                py + 4.0,
                0.92,
                if self.preset_index.is_some() {
                    [0.94, 0.96, 0.98]
                } else {
                    [0.72, 0.78, 0.84]
                },
                screen,
            );
            for row in 0..visible {
                let index = self.scroll + row;
                if index >= count {
                    break;
                }
                let y = LIST_TOP + row as f32 * ROW_HEIGHT;
                let slider = &self.session.set().sliders[index];
                let selected = index == self.selected;
                if selected {
                    ui.rect(4.0, y - 2.0, STUDIO_SIDEBAR_WIDTH - 10.0, ROW_HEIGHT - 4.0, [0.16, 0.20, 0.26], screen);
                }
                let label: String = slider.name.chars().take(22).collect();
                let label_color = if slider.zap {
                    [1.0, 0.6, 0.3]
                } else if selected {
                    [1.0, 1.0, 1.0]
                } else {
                    [0.78, 0.82, 0.86]
                };
                ui.text(&label, 10.0, y + 5.0, 1.4, label_color, screen);
                let track_y = y + 11.0;
                let value = self.current_value(index).clamp(0.0, 100.0);
                ui.rect(TRACK_LEFT, track_y, TRACK_RIGHT - TRACK_LEFT, 6.0, [0.22, 0.25, 0.30], screen);
                let fill = (TRACK_RIGHT - TRACK_LEFT) * value / 100.0;
                ui.rect(TRACK_LEFT, track_y, fill, 6.0, [0.25, 0.75, 0.85], screen);
                ui.rect(TRACK_LEFT + fill - 2.0, track_y - 3.0, 4.0, 12.0, [1.0, 0.85, 0.35], screen);
            }
        }
            let pin_active = self.studio_sidebar_pinned;
            ui.rect(STUDIO_SIDEBAR_WIDTH - 28.0, TITLE_Y - 3.0, 22.0, 19.0, if pin_active { [0.26, 0.34, 0.42] } else { [0.14, 0.16, 0.20] }, screen);
            ui.text("P", STUDIO_SIDEBAR_WIDTH - 21.0, TITLE_Y + 1.0, 1.0, if pin_active { [1.0, 0.90, 0.55] } else { [0.70, 0.75, 0.80] }, screen);
        } else {
            ui.rect(0.0, TITLE_Y, 6.0, 46.0, [0.20, 0.26, 0.33], screen);
        }
        let footer = if !self.status.is_empty() {
            self.status.clone()
        } else {
            "F1: HELP     TAB: MODE     ESC: QUIT".to_owned()
        };
        let show_batch_button = self.workspace == Workspace::Studio && self.mode == Mode::Sliders;
        let footer_width = if show_batch_button {
            state.width - 175.0
        } else {
            state.width - 20.0
        };
        let max_footer_chars = (footer_width / 8.0).max(16.0) as usize;
        let footer: String = footer.chars().take(max_footer_chars).collect();
        ui.text(&footer, 10.0, state.height - 22.0, 1.15, [0.55, 0.62, 0.68], screen);
        if show_batch_button {
            let (bx, by, bw, bh) =
                self.studio_batch_button_rect(state.width, state.height);
            let hovered = self.studio_batch_button_hit(
                self.cursor.x as f32,
                self.cursor.y as f32,
                state.width,
                state.height,
            );
            ui.rect(
                bx,
                by,
                bw,
                bh,
                if hovered { [0.24, 0.38, 0.52] } else { [0.16, 0.27, 0.38] },
                screen,
            );
            ui.rect(bx, by, 2.0, bh, [0.45, 0.72, 0.90], screen);
            ui.text(
                "BATCH BUILD...",
                bx + 13.0,
                by + 5.0,
                1.02,
                [0.88, 0.96, 1.0],
                screen,
            );
        }
        if self.mode == Mode::Edit
            && !self.edit_selection.is_empty()
            && let Some(mesh) = self.current_edit_mesh()
        {
            let mvp = self.compute_mvp(state);
            let mut projected: Vec<Option<(f32, f32)>> = Vec::with_capacity(mesh.positions.len());
            for position in &mesh.positions {
                let clip = mvp * glam::Vec4::new(position[0], position[1], position[2], 1.0);
                if clip.w <= 1e-5 {
                    projected.push(None);
                    continue;
                }
                let ndc = clip.truncate() / clip.w;
                let sx = (ndc.x * 0.5 + 0.5) * state.width;
                let sy = (1.0 - (ndc.y * 0.5 + 0.5)) * state.height;
                projected.push(Some((sx, sy)));
            }
            let selected = |index: u32| self.edit_selection.contains(&(index as u16));
            let mut boundary_edges: Vec<(u32, u32)> = Vec::new();
            let mut all_edges: Vec<(u32, u32)> = Vec::new();
            for tri in mesh.indices.as_chunks::<3>().0 {
                for (a, b) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                    if selected(a) != selected(b) {
                        boundary_edges.push((a, b));
                    } else if selected(a) && selected(b) {
                        all_edges.push((a, b));
                    }
                }
            }
            let edges: &[(u32, u32)] = if boundary_edges.is_empty() {
                &all_edges
            } else {
                &boundary_edges
            };
            let outline_color = [0.20, 0.95, 0.90];
            for &(a, b) in edges.iter().take(6000) {
                let (Some((ax, ay)), Some((bx, by))) = (
                    projected.get(a as usize).copied().flatten(),
                    projected.get(b as usize).copied().flatten(),
                ) else {
                    continue;
                };
                if ax < self.studio_sidebar_width() && bx < self.studio_sidebar_width() {
                    continue;
                }
                ui.line(ax, ay, bx, by, 2.0, outline_color, screen);
            }
        }
        if let Some(((x0, y0), (x1, y1))) = self.selection_box {
            let min_x = x0.min(x1);
            let max_x = x0.max(x1);
            let min_y = y0.min(y1);
            let max_y = y0.max(y1);
            let color = [1.0, 0.85, 0.30];
            let thickness = 2.0;
            ui.rect(min_x, min_y, max_x - min_x, thickness, color, screen);
            ui.rect(min_x, max_y - thickness, max_x - min_x, thickness, color, screen);
            ui.rect(min_x, min_y, thickness, max_y - min_y, color, screen);
            ui.rect(max_x - thickness, min_y, thickness, max_y - min_y, color, screen);
        }
        if self.dragging_lasso && self.lasso_points.len() >= 2 {
            for pair in self.lasso_points.windows(2) {
                ui.line(
                    pair[0].0,
                    pair[0].1,
                    pair[1].0,
                    pair[1].1,
                    2.0,
                    [1.0, 0.85, 0.30],
                    screen,
                );
            }
            if let (Some(first), Some(last)) = (self.lasso_points.first(), self.lasso_points.last()) {
                ui.line(first.0, first.1, last.0, last.1, 1.0, [0.95, 0.72, 0.25], screen);
            }
        }
        if self.mode == Mode::Edit
            && self.edit_tool == EditTool::Brush
            && self.cursor.x as f32 > self.studio_sidebar_width()
            && self.prompt.is_none()
            && !self.settings_open
            && !self.controls_open
            && self.batch_dialog.is_none()
            && self.build_dialog.is_none()
            && self.convert_dialog.is_none()
            && self.import_dialog.is_none()
            && self.preset_dialog.is_none()
            && !self.confirm_quit_open
        {
            let cx = self.cursor.x as f32;
            let cy = self.cursor.y as f32;
            let radius = self.brush_radius;
            let mut previous = (cx + radius, cy);
            for step in 1..=40 {
                let angle = step as f32 / 40.0 * std::f32::consts::TAU;
                let point = (cx + radius * angle.cos(), cy + radius * angle.sin());
                ui.line(
                    previous.0,
                    previous.1,
                    point.0,
                    point.1,
                    1.5,
                    [1.0, 0.85, 0.30],
                    screen,
                );
                previous = point;
            }
        }
        if self.layers_open && !self.settings_open && self.prompt.is_none() {
            let (layer_x, layer_y) = self.layers_origin(state.width);
            let layer_height = LAYERS_HEADER_HEIGHT
                + self.layer_count() as f32 * LAYER_ROW_HEIGHT
                + 6.0;
            ui.rect(layer_x, layer_y, LAYERS_WIDTH, layer_height, [0.065, 0.08, 0.105], screen);
            ui.rect(layer_x, layer_y, LAYERS_WIDTH, 1.0, [0.30, 0.36, 0.44], screen);
            ui.text("LAYERS  (click to toggle)", layer_x + 10.0, layer_y + 6.0, 1.1, [0.85, 0.90, 0.95], screen);
            let mut row = 0usize;
            for shape in &self.session.set().shapes {
                let row_y = layer_y + LAYERS_HEADER_HEIGHT + row as f32 * LAYER_ROW_HEIGHT;
                let visible = !self.hidden_shapes.contains(&shape.name.to_ascii_lowercase());
                let label = format!(
                    "[{}] {}",
                    if visible { "x" } else { " " },
                    shape.name
                );
                let short: String = label.chars().take(26).collect();
                ui.text(
                    &short,
                    layer_x + 10.0,
                    row_y + 3.0,
                    1.0,
                    if visible { [0.86, 0.90, 0.94] } else { [0.45, 0.50, 0.55] },
                    screen,
                );
                row += 1;
            }
            if let Some(mannequin) = &self.mannequin {
                let row_y = layer_y + LAYERS_HEADER_HEIGHT + row as f32 * LAYER_ROW_HEIGHT;
                let label = format!(
                    "[{}] Mannequin ({})",
                    if mannequin.visible { "x" } else { " " },
                    mannequin.session.set().name
                );
                let short: String = label.chars().take(26).collect();
                ui.text(
                    &short,
                    layer_x + 10.0,
                    row_y + 3.0,
                    1.0,
                    if mannequin.visible { [0.86, 0.90, 0.94] } else { [0.45, 0.50, 0.55] },
                    screen,
                );
                row += 1;
            }
            let row_y = layer_y + LAYERS_HEADER_HEIGHT + row as f32 * LAYER_ROW_HEIGHT;
            ui.text(
                &format!("[{}] Textures", if self.show_textures { "x" } else { " " }),
                layer_x + 10.0,
                row_y + 3.0,
                1.0,
                if self.show_textures { [0.86, 0.90, 0.94] } else { [0.45, 0.50, 0.55] },
                screen,
            );
            row += 1;
            let row_y = layer_y + LAYERS_HEADER_HEIGHT + row as f32 * LAYER_ROW_HEIGHT;
            ui.text(
                &format!("[{}] Alpha cutout", if self.alpha_cutout { "x" } else { " " }),
                layer_x + 10.0,
                row_y + 3.0,
                1.0,
                if self.alpha_cutout { [0.86, 0.90, 0.94] } else { [0.45, 0.50, 0.55] },
                screen,
            );
        }
        if self.menu_open {
            let popup_height = MenuAction::ALL.len() as f32 * MENU_ITEM_HEIGHT;
            ui.rect(0.0, MENU_HEIGHT, MENU_WIDTH, popup_height, [0.10, 0.12, 0.16], screen);
            ui.rect(0.0, MENU_HEIGHT, MENU_WIDTH, 1.0, [0.30, 0.35, 0.42], screen);
            ui.rect(MENU_WIDTH - 1.0, MENU_HEIGHT, 1.0, popup_height, [0.30, 0.35, 0.42], screen);
            for (index, action) in MenuAction::ALL.iter().enumerate() {
                let y = MENU_HEIGHT + index as f32 * MENU_ITEM_HEIGHT;
                let hovered = (self.cursor.x as f32) <= MENU_WIDTH
                    && (self.cursor.y as f32) >= y
                    && (self.cursor.y as f32) < y + MENU_ITEM_HEIGHT;
                if hovered {
                    ui.rect(0.0, y, MENU_WIDTH, MENU_ITEM_HEIGHT, [0.20, 0.25, 0.32], screen);
                }
                ui.text(action.label(), 10.0, y + 5.0, 1.15, [0.92, 0.94, 0.96], screen);
            }
        }
        self.build_common_dialogs(&mut ui, state, screen);
        self.draw_dialog_close_button(&mut ui, state, screen);
        ui.vertices
    }

    fn build_common_dialogs(
        &self,
        ui: &mut UiBuilder,
        state: &WindowState,
        screen: (f32, f32),
    ) {
        ui.font_scale = DIALOG_FONT_SCALE;
        if let Some(dialog) = &self.games_dialog {
            let layout = games_dialog_layout(state.width, state.height);
            let x = layout.x;
            let y = layout.y;
            let width = layout.width;
            let height = layout.height;
            let text_chars = |pixel_width: f32, scale: f32| -> usize {
                ((pixel_width / (scale * DIALOG_FONT_SCALE * 6.3)).floor() as usize).max(4)
            };
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            ui.rect(x, y, width, height, [0.10, 0.12, 0.16], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title: String = "Games & managed libraries"
                .chars()
                .take(text_chars(width - 48.0, 1.4))
                .collect();
            ui.text(&title, x + 16.0, y + 10.0, 1.4, [0.96, 0.98, 0.96], screen);
            let subtitle: String = "Up/Down select | Enter/Space toggle managed | P set path to add | Backspace clear path | Esc closes"
                .chars()
                .take(text_chars(width - 32.0, 0.85))
                .collect();
            ui.text(&subtitle, x + 16.0, y + 38.0, 0.85, [0.66, 0.74, 0.82], screen);
            for (index, row) in dialog.rows.iter().take(layout.max_rows).enumerate() {
                let row_y = layout.list_top + index as f32 * layout.row_height;
                let selected = index == dialog.selected;
                if selected {
                    ui.rect(
                        x + 12.0,
                        row_y - 2.0,
                        width - 24.0,
                        layout.row_height - 3.0,
                        [0.20, 0.27, 0.35],
                        screen,
                    );
                }
                let line1 = format!(
                    "[{}] {} ({}){}  -- {}",
                    if row.managed { "x" } else { " " },
                    row.name,
                    row.id,
                    if row.deploy_supported {
                        ""
                    } else {
                        "  (detect only; deploy not supported yet)"
                    },
                    if row.managed { "managed" } else { "not managed" }
                );
                let line1: String = line1
                    .chars()
                    .take(text_chars(width - 44.0, 1.0))
                    .collect();
                ui.text(
                    &line1,
                    x + 18.0,
                    row_y + 3.0,
                    1.0,
                    if !row.managed {
                        [0.64, 0.70, 0.76]
                    } else if selected {
                        [1.0, 0.94, 0.74]
                    } else {
                        [0.86, 0.94, 0.88]
                    },
                    screen,
                );
                let line2 = match (&row.install_dir, &row.install_source) {
                    (Some(dir), Some(source)) => format!(
                        "install: {dir}  [{source}]{}",
                        if row.configured_path.is_some() && !source.starts_with("config")
                        {
                            "  (manual path configured)"
                        } else {
                            ""
                        }
                    ),
                    (Some(dir), None) => format!("install: {dir}"),
                    _ if row.configured_path.is_some() => format!(
                        "configured path not found: {}  -- press P/Set path to fix",
                        row.configured_path.as_deref().unwrap_or("")
                    ),
                    _ => "not detected -- press P/Set path... to add this game".to_owned(),
                };
                let line2 = if let Some(prefix) = &row.prefix_dir {
                    format!("{line2}  |  prefix: {prefix}")
                } else {
                    line2
                };
                let line2: String = line2
                    .chars()
                    .take(text_chars(width - 44.0, 0.84))
                    .collect();
                ui.text(&line2, x + 18.0, row_y + 24.0, 0.84, [0.62, 0.70, 0.78], screen);
            }
            let message: String = dialog
                .message
                .chars()
                .take(text_chars(width - 32.0, 0.88))
                .collect();
            let lower = dialog.message.to_ascii_lowercase();
            let message_color = if lower.contains("error")
                || lower.contains("failed")
                || lower.contains("not found")
            {
                [1.0, 0.62, 0.48]
            } else {
                [0.68, 0.84, 0.72]
            };
            ui.text(
                &message,
                x + 16.0,
                y + height - 60.0,
                0.88,
                message_color,
                screen,
            );
            let compact = layout.actions[0].2 < 100.0;
            let labels = if compact {
                ["Toggle", "Path...", "Clear", "Close"]
            } else {
                ["Toggle managed", "Set path...", "Clear path", "Close"]
            };
            for (index, rect) in layout.actions.iter().enumerate() {
                let bg = match index {
                    0 => [0.16, 0.24, 0.19],
                    1 => [0.14, 0.24, 0.30],
                    2 => [0.24, 0.19, 0.15],
                    _ => [0.17, 0.20, 0.26],
                };
                ui.rect(rect.0, rect.1, rect.2, rect.3, bg, screen);
                let label: String = labels[index]
                    .chars()
                    .take(text_chars(rect.2 - 12.0, 0.92))
                    .collect();
                ui.text(
                    &label,
                    rect.0 + 6.0,
                    rect.1 + 6.0,
                    0.92,
                    [0.88, 0.94, 0.96],
                    screen,
                );
            }
        }
        if let Some(prompt) = &self.prompt {
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            let width = (state.width - 80.0)
                .clamp(360.0, 720.0)
                .min((state.width - 12.0).max(260.0));
            let x = (state.width - width) * 0.5;
            let y = (state.height * 0.30).max(MENU_HEIGHT + 40.0);
            ui.rect(x, y, width, 128.0, [0.12, 0.14, 0.18], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title_chars = (((width - 32.0) / (1.4 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(12);
            let title: String = prompt.title.chars().take(title_chars).collect();
            ui.text(&title, x + 16.0, y + 12.0, 1.4, [0.96, 0.96, 0.96], screen);
            ui.rect(x + 16.0, y + 40.0, width - 32.0, 30.0, [0.05, 0.06, 0.08], screen);
            let mut text_value = if prompt.secret {
                "*".repeat(prompt.value.chars().count())
            } else {
                prompt.value.clone()
            };
            let value_chars = (((width - 44.0) / (1.3 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(12);
            if text_value.chars().count() > value_chars {
                text_value = text_value
                    .chars()
                    .rev()
                    .take(value_chars.saturating_sub(2))
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
                text_value = format!("..{text_value}");
            }
            text_value.push('_');
            ui.text(&text_value, x + 22.0, y + 48.0, 1.3, [1.0, 0.92, 0.68], screen);
            let hint_chars = (((width - 32.0) / (1.0 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(12);
            let hint: String = prompt.hint.chars().take(hint_chars).collect();
            ui.text(&hint, x + 16.0, y + 82.0, 1.0, [0.68, 0.74, 0.80], screen);
            ui.text(
                "ENTER OK   ESC CANCEL   BACKSPACE",
                x + 16.0,
                y + 102.0,
                0.95,
                [0.55, 0.62, 0.68],
                screen,
            );
        }
        if self.settings_open {
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            let width = (state.width - 80.0)
                .clamp(420.0, 720.0)
                .min((state.width - 12.0).max(280.0));
            let height = (state.height - 60.0)
                .clamp(320.0, 580.0)
                .min((state.height - 12.0).max(240.0));
            let x = (state.width - width) * 0.5;
            let y = (state.height - height) * 0.5;
            ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title_chars = (((width - 32.0) / (1.45 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(12);
            let title: String = "Settings - controls & feel".chars().take(title_chars).collect();
            ui.text(&title, x + 16.0, y + 12.0, 1.45, [0.96, 0.96, 0.96], screen);
            let hint_chars = (((width - 32.0) / (0.95 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(12);
            let hint: String = "UP/DOWN SELECT   ENTER REBIND KEY   LEFT/RIGHT ADJUST VALUE   ESC CLOSE/SAVE"
                .chars()
                .take(hint_chars)
                .collect();
            ui.text(&hint, x + 16.0, y + 34.0, 0.95, [0.65, 0.72, 0.80], screen);
            let row_height = 22.0f32;
            let max_rows = ((height - 68.0) / row_height).floor().max(1.0) as usize;
            let start_row = if self.settings_selected >= max_rows {
                self.settings_selected + 1 - max_rows
            } else {
                0
            };
            for row in 0..max_rows {
                let index = start_row + row;
                if index >= Settings::row_count() {
                    break;
                }
                let row_y = y + 56.0 + row as f32 * row_height;
                let selected = index == self.settings_selected;
                if selected {
                    ui.rect(
                        x + 10.0,
                        row_y - 2.0,
                        width - 20.0,
                        row_height - 2.0,
                        [0.20, 0.26, 0.34],
                        screen,
                    );
                }
                let label = Settings::row_label(index);
                let value = if Some(index) == self.capturing_binding {
                    "press a key... (Esc cancel)".to_owned()
                } else if index == ACTION_COUNT + 6 {
                    if self.nexus_key_set {
                        match &self.nexus_user {
                            Some(user) => format!("set ({user}) — Enter to change"),
                            None => "set — Enter to change".to_owned(),
                        }
                    } else {
                        "not set — Enter to set".to_owned()
                    }
                } else if index == ACTION_COUNT + 8 {
                    self.game_paths
                        .fo4_game_path
                        .clone()
                        .unwrap_or_else(|| "(auto-detect)".to_owned())
                } else if index == ACTION_COUNT + 9 {
                    self.game_paths
                        .fo4_prefix_path
                        .clone()
                        .unwrap_or_else(|| "(auto-detect)".to_owned())
                } else if index == ACTION_COUNT + 10 {
                    self.game_paths
                        .fo4_launch_command
                        .clone()
                        .unwrap_or_else(|| "(Steam default)".to_owned())
                } else if index == ACTION_COUNT + 11 {
                    "(Enter opens)".to_owned()
                } else {
                    self.settings.row_value(index)
                };
                let color = if selected {
                    [1.0, 0.95, 0.78]
                } else if index < ACTION_COUNT {
                    [0.82, 0.86, 0.90]
                } else {
                    [0.70, 0.82, 0.88]
                };
                let label_chars = (((width - 235.0) / (1.05 * DIALOG_FONT_SCALE * 6.3))
                    .floor() as usize)
                    .max(10);
                let label_short: String = label.chars().take(label_chars).collect();
                ui.text(&label_short, x + 18.0, row_y, 1.05, color, screen);
                let value_x = x + width - 195.0;
                let value_chars = ((180.0 / (1.05 * DIALOG_FONT_SCALE * 6.3)).floor() as usize)
                    .max(8);
                let truncated_tail = if (index == ACTION_COUNT + 8
                    || index == ACTION_COUNT + 9
                    || index == ACTION_COUNT + 10)
                    && value.chars().count() > value_chars
                {
                    let tail: String = value
                        .chars()
                        .rev()
                        .take(value_chars.saturating_sub(1))
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect();
                    Some(format!("~{tail}"))
                } else {
                    None
                };
                let value_short: String = truncated_tail
                    .unwrap_or_else(|| value.chars().take(value_chars).collect());
                ui.text(&value_short, value_x, row_y, 1.05, color, screen);
            }
            let path_chars = (((width - 32.0) / (0.9 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(12);
            let path_text: String = format!("config: {}", self.settings_path.display())
                .chars()
                .take(path_chars)
                .collect();
            ui.text(
                &path_text,
                x + 16.0,
                y + height - 20.0,
                0.9,
                [0.50, 0.57, 0.64],
                screen,
            );
        }
        if self.controls_open {
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            let width = (state.width - 60.0)
                .clamp(520.0, 1180.0)
                .min((state.width - 12.0).max(300.0));
            let height = (state.height - 50.0)
                .clamp(420.0, 760.0)
                .min((state.height - 12.0).max(240.0));
            let x = (state.width - width) * 0.5;
            let y = (state.height - height) * 0.5;
            ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title = ui.fit_text("Controls / Help", width - 84.0, 2.0);
            ui.text(&title, x + 20.0, y + 12.0, 2.0, [0.97, 0.98, 1.0], screen);
            let subtitle = ui.fit_text(
                "F1 or Esc closes  |  Up/Down, PgUp/PgDn or mouse wheel scrolls",
                width - 36.0,
                0.95,
            );
            ui.text(
                &subtitle,
                x + 20.0,
                y + 48.0,
                0.95,
                [0.66, 0.74, 0.82],
                screen,
            );
            ui.rect(x + 18.0, y + 68.0, width - 36.0, 1.0, [0.24, 0.29, 0.36], screen);
            let body_scale = 1.06;
            let header_scale = 1.28;
            let wrapped: Vec<String> = self
                .controls_lines()
                .iter()
                .flat_map(|line| ui.wrap_text(line, width - 48.0, body_scale))
                .collect();
            let row_height = 24.5_f32;
            let content_top = y + 78.0;
            let max_rows = ((height - 78.0 - 36.0) / row_height).floor().max(1.0) as usize;
            let max_scroll = wrapped.len().saturating_sub(max_rows);
            let scroll = self.controls_scroll.min(max_scroll);
            for row in 0..max_rows {
                let index = scroll + row;
                let Some(line) = wrapped.get(index) else {
                    break;
                };
                let row_y = content_top + row as f32 * row_height;
                let trimmed = line.trim();
                let is_header = !trimmed.is_empty()
                    && trimmed
                        .chars()
                        .all(|ch| ch.is_ascii_uppercase() || ch == ' ' || ch == '/');
                if is_header {
                    ui.text(
                        line,
                        x + 20.0,
                        row_y,
                        header_scale,
                        [1.0, 0.86, 0.55],
                        screen,
                    );
                } else {
                    ui.text(
                        line,
                        x + 20.0,
                        row_y,
                        body_scale,
                        [0.86, 0.90, 0.95],
                        screen,
                    );
                }
            }
            let range = format!(
                "{}-{} / {}",
                scroll + 1,
                (scroll + max_rows).min(wrapped.len()),
                wrapped.len()
            );
            let range_width = ui.text_width(&range, 0.95);
            ui.text(
                &range,
                x + width - 20.0 - range_width,
                y + height - 25.0,
                0.95,
                [0.60, 0.68, 0.76],
                screen,
            );
        }
        if let Some(dialog) = &self.batch_dialog {
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            let width = (state.width - 80.0)
                .clamp(440.0, 800.0)
                .min((state.width - 12.0).max(300.0));
            let height = (state.height - 60.0)
                .clamp(340.0, 430.0)
                .min((state.height - 12.0).max(280.0));
            let x = (state.width - width) * 0.5;
            let y = (state.height - height) * 0.5;
            ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title_chars = (((width - 32.0) / (1.35 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(12);
            let title: String = if dialog.busy {
                "Batch Build - running (progress updates live below)"
            } else {
                "Batch Build (all/filtered BodySlide sets in project)"
            }
            .chars()
            .take(title_chars)
            .collect();
            ui.text(&title, x + 16.0, y + 12.0, 1.35, [0.96, 0.96, 0.96], screen);
            let hint_chars = (((width - 32.0) / (0.86 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(12);
            let hint: String = if dialog.busy {
                "BATCH BUILD RUNNING   BUILDING SETS   PROGRESS BELOW"
            } else {
                "UP/DOWN FIELD   TYPE EDIT   ENTER NEXT/CYCLE/BUILD   LEFT/RIGHT PROFILE OR POLICY   ESC CANCEL"
            }
            .chars()
            .take(hint_chars)
            .collect();
            ui.text(&hint, x + 16.0, y + 34.0, 0.86, [0.65, 0.72, 0.80], screen);
            let row_height = 29.0f32;
            for index in 0..BATCH_FIELD_COUNT {
                let row_y = y + 54.0 + index as f32 * row_height;
                let selected = dialog.selected == index;
                if selected {
                    ui.rect(
                        x + 10.0,
                        row_y - 2.0,
                        width - 20.0,
                        row_height - 3.0,
                        [0.20, 0.26, 0.34],
                        screen,
                    );
                }
                let reserved = if index == 5 { 170.0 } else { 24.0 };
                let label_chars = (((width - reserved)
                    / (0.95 * DIALOG_FONT_SCALE * 6.3))
                    .floor() as usize)
                    .max(10);
                let label_source = if index == 8 && dialog.busy {
                    "BUILDING...".to_owned()
                } else {
                    BatchDialog::field_label(index)
                };
                let label: String = label_source.chars().take(label_chars).collect();
                if index >= 8 {
                    let (button_bg, button_edge) = if index == 8 {
                        if dialog.busy {
                            ([0.13, 0.16, 0.20], [0.27, 0.31, 0.36])
                        } else {
                            ([0.14, 0.34, 0.50], [0.48, 0.76, 0.98])
                        }
                    } else if dialog.busy {
                        ([0.13, 0.15, 0.18], [0.25, 0.28, 0.32])
                    } else {
                        ([0.25, 0.27, 0.31], [0.48, 0.52, 0.58])
                    };
                    ui.rect(
                        x + 16.0,
                        row_y - 2.0,
                        width - 32.0,
                        row_height - 3.0,
                        button_bg,
                        screen,
                    );
                    ui.rect(x + 16.0, row_y - 2.0, 3.0, row_height - 3.0, button_edge, screen);
                }
                let label_color = if index == 8 && !dialog.busy {
                    [1.0, 0.96, 0.82]
                } else if dialog.busy {
                    [0.52, 0.56, 0.60]
                } else if selected {
                    [1.0, 0.92, 0.72]
                } else {
                    [0.75, 0.82, 0.88]
                };
                ui.text(&label, x + 18.0, row_y, 0.95, label_color, screen);
                if index < 7 {
                    let use_placeholder = index == 0 && dialog.preset.is_empty();
                    let value = match index {
                        0 if use_placeholder => "(current Studio slider values)".to_owned(),
                        0 => dialog.preset.clone(),
                        1 => dialog.filter.clone(),
                        2 => dialog.mod_name.clone(),
                        3 => dialog.output_dir.clone(),
                        4 => dialog.first_person_nif.clone(),
                        5 => {
                            if dialog.first_person_raw {
                                "on (copy source raw)".to_owned()
                            } else {
                                "off (morph per set)".to_owned()
                            }
                        }
                        _ => {
                            if dialog.profile.is_empty() {
                                "(none)".to_owned()
                            } else {
                                dialog.profile.clone()
                            }
                        }
                    };
                    let value_chars = (((width - 44.0)
                        / (0.92 * DIALOG_FONT_SCALE * 6.3))
                        .floor() as usize)
                        .max(10);
                    let mut shown: String = if index == 5 || index == 6 {
                        if selected {
                            format!("< {value} >")
                        } else {
                            value
                        }
                    } else {
                        value
                    }
                    .chars()
                    .take(value_chars)
                    .collect();
                    if selected && index != 5 && index != 6 {
                        shown.push('_');
                    }
                    ui.rect(
                        x + 18.0,
                        row_y + 11.0,
                        width - 36.0,
                        16.0,
                        [0.055, 0.07, 0.09],
                        screen,
                    );
                    ui.text(
                        &shown,
                        x + 22.0,
                        row_y + 12.5,
                        0.92,
                        if use_placeholder {
                            [0.55, 0.63, 0.70]
                        } else {
                            [1.0, 0.94, 0.78]
                        },
                        screen,
                    );
                } else if index == 7 {
                    let policy = BATCH_CONFLICT_POLICIES[dialog.conflict.min(3)];
                    ui.text(
                        &format!("policy: {policy}"),
                        x + width - 150.0,
                        row_y,
                        1.0,
                        [0.78, 0.94, 0.86],
                        screen,
                    );
                }
            }
            if dialog.busy {
                let progress = self
                    .batch_progress
                    .lock()
                    .map(|state| state.clone())
                    .unwrap_or_default();
                let completed = progress.built + progress.skipped + progress.failed;
                let percent = if progress.total == 0 {
                    0.0
                } else if let Some(current) = progress.current_set.as_deref() {
                    if current.starts_with("packaging") {
                        100.0
                    } else if completed < progress.total {
                        ((progress.completed as f32 + 0.5) / progress.total as f32) * 100.0
                    } else {
                        (progress.completed as f32 / progress.total as f32) * 100.0
                    }
                } else {
                    (progress.completed as f32 / progress.total.max(1) as f32) * 100.0
                }
                .clamp(0.0, 100.0);
                let status_line = if progress.total == 0 {
                    progress
                        .current_set
                        .clone()
                        .unwrap_or_else(|| "Batch build starting...".to_owned())
                } else if let Some(current) = progress.current_set.as_deref() {
                    if current.starts_with("packaging") {
                        format!(
                            "Batch build {:.0}%: {} ({} sets)",
                            percent, current, progress.total
                        )
                    } else {
                        format!(
                            "Batch build {:.0}%: set {}/{} - {} | built {}, skipped {}, failed {}",
                            percent,
                            (progress.completed + 1).min(progress.total),
                            progress.total,
                            current,
                            progress.built,
                            progress.skipped,
                            progress.failed
                        )
                    }
                } else {
                    format!(
                        "Batch build {:.0}%: {}/{} sets | built {}, skipped {}, failed {}",
                        percent,
                        progress.completed,
                        progress.total,
                        progress.built,
                        progress.skipped,
                        progress.failed
                    )
                };
                let status_chars = (((width - 32.0)
                    / (0.95 * DIALOG_FONT_SCALE * 6.3))
                    .floor() as usize)
                    .max(12);
                let status_line: String = status_line.chars().take(status_chars).collect();
                ui.text(
                    &status_line,
                    x + 16.0,
                    y + height - 66.0,
                    0.95,
                    [0.86, 0.95, 1.0],
                    screen,
                );
                let bar_x = x + 16.0;
                let bar_y = y + height - 42.0;
                let bar_w = width - 32.0;
                let bar_h = 14.0;
                ui.rect(bar_x, bar_y, bar_w, bar_h, [0.055, 0.07, 0.09], screen);
                let fill_w = bar_w * (percent / 100.0);
                if fill_w > 0.0 {
                    ui.rect(bar_x, bar_y, fill_w, bar_h, [0.20, 0.62, 0.88], screen);
                }
                ui.rect(bar_x, bar_y, bar_w, 1.0, [0.32, 0.40, 0.48], screen);
            } else if !dialog.message.is_empty() {
                let error_chars = (((width - 32.0) / (0.95 * DIALOG_FONT_SCALE * 6.3)).floor()
                    as usize)
                    .max(12);
                let error_short: String = dialog.message.chars().take(error_chars).collect();
                ui.text(
                    &error_short,
                    x + 16.0,
                    y + height - 24.0,
                    0.95,
                    [1.0, 0.62, 0.48],
                    screen,
                );
            }
        }
        if let Some(dialog) = &self.convert_dialog {
            let width = (state.width - 70.0)
                .clamp(480.0, 880.0)
                .min((state.width - 12.0).max(300.0));
            let height = (state.height - 40.0)
                .clamp(400.0, 430.0)
                .min((state.height - 12.0).max(300.0));
            let x = ((state.width - width) * 0.5).max(0.0);
            let y = ((state.height - height) * 0.5).max(0.0);
            let text_chars = |pixel_width: f32, scale: f32| -> usize {
                ((pixel_width / (scale * DIALOG_FONT_SCALE * 6.3)).floor() as usize).max(4)
            };
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title: String = "Convert to Body (CBBE Physics / 3BBB compatible sets)"
                .chars()
                .take(text_chars(width - 32.0, 1.4))
                .collect();
            ui.text(&title, x + 16.0, y + 10.0, 1.4, [0.96, 0.96, 0.96], screen);
            let hint: String = "UP/DOWN field  |  TYPE edit  |  LEFT/RIGHT cycles set/mode/profile  |  ENTER refresh/next/convert  |  F5 refresh sets  |  ESC cancel"
                .chars()
                .take(text_chars(width - 32.0, 0.90))
                .collect();
            ui.text(&hint, x + 16.0, y + 32.0, 0.90, [0.65, 0.72, 0.80], screen);
            let source_line: String = format!(
                "Source: {}  ->  Target: {}  ({} candidate(s))",
                dialog.source_label,
                if dialog.target_set.is_empty() {
                    "(none)"
                } else {
                    dialog.target_set.as_str()
                },
                dialog.target_sets.len()
            )
            .chars()
            .take(text_chars(width - 32.0, 0.90))
            .collect();
            ui.text(&source_line, x + 16.0, y + 50.0, 0.90, [0.86, 0.78, 0.56], screen);
            let body_mode = dialog.mode.min(1) == 0;
            let preview_line = if body_mode {
                if let Some(plan) = &dialog.plan {
                    plan.describe()
                } else {
                    dialog
                        .preview_error
                        .clone()
                        .unwrap_or_else(|| "no target body set selected".to_owned())
                }
            } else {
                "Conform mode: derives target body slider data for the current outfit; rebuild afterward with Build Mod or Batch Build."
                    .to_owned()
            };
            let preview_line: String = preview_line
                .chars()
                .take(text_chars(width - 32.0, 0.88))
                .collect();
            let preview_color = if body_mode && dialog.plan.is_none() {
                [1.0, 0.62, 0.48]
            } else {
                [0.68, 0.86, 0.78]
            };
            ui.text(&preview_line, x + 16.0, y + 66.0, 0.88, preview_color, screen);
            if let Some(plan) = &dialog.plan
                && !plan.warnings.is_empty()
            {
                let warning_line: String = format!(
                    "! {} warning(s): {}",
                    plan.warnings.len(),
                    plan.warnings
                        .iter()
                        .take(2)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(" | ")
                )
                .chars()
                .take(text_chars(width - 32.0, 0.84))
                .collect();
                ui.text(&warning_line, x + 16.0, y + 82.0, 0.84, [1.0, 0.76, 0.42], screen);
                let extra_warning: String = if plan.warnings.len() > 2 {
                    format!("! +{} more warning(s); see CONVERT result/CLI studio convert --dry-run", plan.warnings.len() - 2)
                } else {
                    String::new()
                }
                .chars()
                .take(text_chars(width - 32.0, 0.84))
                .collect();
                ui.text(&extra_warning, x + 16.0, y + 96.0, 0.84, [0.92, 0.72, 0.44], screen);
            }
            let row_start = y + 114.0;
            let row_height = ((height - 148.0) / CONVERT_FIELD_COUNT as f32).clamp(22.0, 28.0);
            for index in 0..CONVERT_FIELD_COUNT {
                let row_y = row_start + index as f32 * row_height;
                let selected = dialog.selected == index;
                if selected {
                    ui.rect(
                        x + 10.0,
                        row_y - 2.0,
                        width - 20.0,
                        row_height - 2.0,
                        [0.20, 0.26, 0.34],
                        screen,
                    );
                }
                let label: String = ConvertDialog::field_label(index)
                    .chars()
                    .take(text_chars(width - 36.0, 0.96))
                    .collect();
                let dimmed = !body_mode && (3..=6).contains(&index);
                let label_color = if selected {
                    [1.0, 0.92, 0.72]
                } else if dimmed {
                    [0.48, 0.54, 0.60]
                } else if index == 7 {
                    [0.72, 0.94, 0.80]
                } else if index == 8 {
                    [0.92, 0.72, 0.68]
                } else {
                    [0.75, 0.82, 0.88]
                };
                ui.text(&label, x + 18.0, row_y, 0.96, label_color, screen);
                if (0..=6).contains(&index) {
                    let value = match index {
                        0 => {
                            if dialog.target_dir.is_empty() {
                                "(current project + mannequin dirs)".to_owned()
                            } else {
                                dialog.target_dir.clone()
                            }
                        }
                        1 => {
                            if dialog.target_set.is_empty() {
                                "(none - set target dir and refresh)".to_owned()
                            } else {
                                dialog.target_set.clone()
                            }
                        }
                        2 => CONVERT_MODE_LABELS[dialog.mode.min(1)].to_owned(),
                        3 => dialog.mod_name.clone(),
                        4 => dialog.out_nif.clone(),
                        5 => {
                            if dialog.profile.is_empty() {
                                "(none)".to_owned()
                            } else {
                                dialog.profile.clone()
                            }
                        }
                        _ => {
                            if dialog.bundle_textures {
                                "on".to_owned()
                            } else {
                                "off".to_owned()
                            }
                        }
                    };
                    let value_chars = text_chars((width - 44.0).max(20.0), 0.90);
                    if index == 6 {
                        let box_text = format!(
                            "[{}] {}",
                            if dialog.bundle_textures { "x" } else { " " },
                            value
                        );
                        ui.text(
                            &box_text,
                            x + width - 96.0,
                            row_y,
                            0.95,
                            if dimmed {
                                [0.48, 0.54, 0.60]
                            } else {
                                [0.85, 0.92, 0.96]
                            },
                            screen,
                        );
                        continue;
                    }
                    let cycle = matches!(index, 1 | 2 | 5)
                        || (index == 0 && dialog.target_dir.is_empty());
                    let shown_value = if dimmed {
                        "(body mode only)".to_owned()
                    } else if cycle {
                        format!("< {value} >")
                    } else {
                        value
                    };
                    let mut shown: String = if index == 3 && body_mode && dialog.mod_name.trim().is_empty() {
                        "(NIF only)".to_owned()
                    } else if index == 4
                        && body_mode
                        && dialog.out_nif.trim().is_empty()
                        && !dialog.mod_name.trim().is_empty()
                    {
                        "(mod only)".to_owned()
                    } else {
                        shown_value
                    }
                    .chars()
                    .take(value_chars)
                    .collect();
                    if selected && !matches!(index, 1 | 2 | 5) && !(index == 0 && dialog.target_dir.is_empty()) {
                        shown.push('_');
                    }
                    ui.rect(
                        x + 18.0,
                        row_y + 11.0,
                        width - 36.0,
                        16.0,
                        if dimmed {
                            [0.085, 0.10, 0.125]
                        } else {
                            [0.055, 0.07, 0.09]
                        },
                        screen,
                    );
                    ui.text(
                        &shown,
                        x + 22.0,
                        row_y + 12.0,
                        0.90,
                        if dimmed {
                            [0.46, 0.52, 0.58]
                        } else {
                            [1.0, 0.94, 0.78]
                        },
                        screen,
                    );
                }
            }
            if !dialog.message.is_empty() {
                let error: String = dialog
                    .message
                    .chars()
                    .take(text_chars(width - 32.0, 0.92))
                    .collect();
                ui.text(&error, x + 16.0, y + height - 22.0, 0.92, [1.0, 0.60, 0.46], screen);
            }
        }
        if let Some(dialog) = &self.build_dialog {
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            let width = (state.width - 90.0)
                .clamp(440.0, 760.0)
                .min((state.width - 12.0).max(300.0));
            let height = (state.height - 60.0)
                .clamp(340.0, 400.0)
                .min((state.height - 12.0).max(280.0));
            let x = (state.width - width) * 0.5;
            let y = (state.height - height) * 0.5;
            ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title_chars = (((width - 32.0) / (1.4 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(12);
            let title: String = "Build Mod from current Slider/Edit state"
                .chars()
                .take(title_chars)
                .collect();
            ui.text(&title, x + 16.0, y + 12.0, 1.4, [0.96, 0.96, 0.96], screen);
            let hint_chars = (((width - 32.0) / (0.92 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(12);
            let hint: String = "UP/DOWN FIELD   TYPE EDIT   ENTER NEXT/TOGGLE/BUILD   LEFT/RIGHT PROFILE   ESC CANCEL"
                .chars()
                .take(hint_chars)
                .collect();
            ui.text(&hint, x + 16.0, y + 34.0, 0.92, [0.65, 0.72, 0.80], screen);
            let row_height = 32.0f32;
            for index in 0..BUILD_FIELD_COUNT {
                let row_y = y + 58.0 + index as f32 * row_height;
                let selected = dialog.selected == index;
                if selected {
                    ui.rect(
                        x + 10.0,
                        row_y - 2.0,
                        width - 20.0,
                        row_height - 3.0,
                        [0.20, 0.26, 0.34],
                        screen,
                    );
                }
                let label_chars = (((width - 36.0) / (1.0 * DIALOG_FONT_SCALE * 6.3)).floor()
                    as usize)
                    .max(12);
                let label: String = BuildDialog::field_label(index)
                    .chars()
                    .take(label_chars)
                    .collect();
                let label_color = if selected { [1.0, 0.92, 0.72] } else { [0.75, 0.82, 0.88] };
                ui.text(&label, x + 18.0, row_y, 1.0, label_color, screen);
                if index < 4 {
                    let value = match index {
                        0 => dialog.mod_name.clone(),
                        1 => dialog.craft_name.clone(),
                        2 => dialog.first_person.clone(),
                        _ => {
                            if dialog.profile.is_empty() {
                                "(none)".to_owned()
                            } else {
                                dialog.profile.clone()
                            }
                        }
                    };
                    let value_chars = (((width - 44.0)
                        / (0.95 * DIALOG_FONT_SCALE * 6.3))
                        .floor() as usize)
                        .max(10);
                    let mut shown: String = if index == 3 {
                        if selected {
                            format!("< {value} >")
                        } else {
                            value
                        }
                    } else {
                        value
                    }
                    .chars()
                    .take(value_chars)
                    .collect();
                    if selected && index != 3 {
                        shown.push('_');
                    }
                    ui.rect(
                        x + 18.0,
                        row_y + 12.0,
                        width - 36.0,
                        17.0,
                        [0.055, 0.07, 0.09],
                        screen,
                    );
                    ui.text(&shown, x + 22.0, row_y + 14.0, 0.95, [1.0, 0.94, 0.78], screen);
                } else if index == 4 {
                    let state_text = if dialog.bundle_textures { "on" } else { "off" };
                    ui.text(
                        &format!("[{}]", if dialog.bundle_textures { "x" } else { " " }),
                        x + width - 100.0,
                        row_y,
                        1.05,
                        [0.85, 0.92, 0.96],
                        screen,
                    );
                    ui.text(
                        state_text,
                        x + width - 66.0,
                        row_y,
                        1.05,
                        [0.85, 0.92, 0.96],
                        screen,
                    );
                }
            }
            if !dialog.message.is_empty() {
                let error_chars = (((width - 32.0) / (0.98 * DIALOG_FONT_SCALE * 6.3)).floor()
                    as usize)
                    .max(12);
                let error_short: String = dialog.message.chars().take(error_chars).collect();
                ui.text(&error_short, x + 16.0, y + height - 24.0, 0.98, [1.0, 0.55, 0.42], screen);
            }
        }
        if let Some(dialog) = &self.import_dialog {
            let layout = import_layout(state.width, state.height);
            let x = layout.x;
            let y = layout.y;
            let width = layout.width;
            let height = layout.height;
            let text_chars = |pixel_width: f32, scale: f32| -> usize {
                ((pixel_width / (scale * DIALOG_FONT_SCALE * 6.3)).floor() as usize).max(4)
            };
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title: String = "Import Clothing from Mods"
                .chars()
                .take(text_chars(width - 84.0, 1.4))
                .collect();
            ui.text(&title, x + 16.0, y + 10.0, 1.4, [0.96, 0.96, 0.96], screen);
            ui.logo(x + width - 42.0, y + 6.0, 28.0, 28.0, screen);
            let subtitle: String = "Up/Down select | type to filter or paste a .nif path | Enter imports | Esc cancels"
                .chars()
                .take(text_chars(width - 32.0, 0.92))
                .collect();
            ui.text(&subtitle, x + 16.0, y + 34.0, 0.92, [0.65, 0.72, 0.80], screen);
            let (fx, fy, fw, fh) = layout.field;
            ui.rect(fx, fy, fw, fh, [0.055, 0.07, 0.09], screen);
            let field_chars = text_chars((fw - 10.0).max(20.0), 1.0);
            if dialog.filter.is_empty() {
                let placeholder: String = "(type to filter mods/NIFs or paste a .nif path)"
                    .chars()
                    .take(field_chars)
                    .collect();
                ui.text(&placeholder, fx + 5.0, fy + 5.0, 1.0, [0.42, 0.48, 0.55], screen);
            } else {
                let mut shown: String = dialog
                    .filter
                    .chars()
                    .take(field_chars.saturating_sub(1))
                    .collect();
                shown.push('_');
                ui.text(&shown, fx + 5.0, fy + 5.0, 1.0, [1.0, 0.94, 0.78], screen);
            }
            let max_scroll = dialog.filtered.len().saturating_sub(layout.max_rows);
            let start = dialog.scroll.min(max_scroll);
            if dialog.filtered.is_empty() {
                let empty: String = if dialog.filter.is_empty() {
                    "no .nif files found in installed mods; type a .nif path above"
                } else {
                    "no matching clothing NIFs (type a full .nif path above to import directly)"
                }
                .chars()
                .take(text_chars(width - 32.0, 0.98))
                .collect();
                ui.text(&empty, x + 16.0, layout.list_top, 0.98, [0.60, 0.68, 0.76], screen);
            } else {
                for row in 0..layout.max_rows {
                    let position = start + row;
                    let Some(candidate_index) = dialog.filtered.get(position).copied() else {
                        break;
                    };
                    let Some(candidate) = dialog.candidates.get(candidate_index) else {
                        continue;
                    };
                    let row_y = layout.list_top + row as f32 * layout.row_height;
                    let selected = position == dialog.selected;
                    if selected {
                        ui.rect(
                            x + 12.0,
                            row_y - 1.0,
                            width - 24.0,
                            layout.row_height - 2.0,
                            [0.20, 0.26, 0.34],
                            screen,
                        );
                    }
                    let label: String = candidate
                        .label
                        .chars()
                        .take(text_chars(width - 44.0, 0.96))
                        .collect();
                    ui.text(
                        &label,
                        x + 16.0,
                        row_y + 2.0,
                        0.96,
                        if selected {
                            [1.0, 0.94, 0.74]
                        } else {
                            [0.80, 0.86, 0.90]
                        },
                        screen,
                    );
                }
            }
            let info = if dialog.message.is_empty() {
                format!(
                    "{} candidate(s) in installed mods{}",
                    dialog.candidates.len(),
                    if dialog.filtered.len() != dialog.candidates.len() {
                        format!(" ({} shown)", dialog.filtered.len())
                    } else {
                        String::new()
                    }
                )
            } else {
                dialog.message.clone()
            };
            let info: String = info.chars().take(text_chars(width - 32.0, 0.95)).collect();
            let info_color = if dialog.message.is_empty() {
                [0.60, 0.68, 0.76]
            } else {
                [1.0, 0.68, 0.52]
            };
            ui.text(&info, x + 16.0, y + height - 64.0, 0.95, info_color, screen);
            let (ix, iy, iw, ih) = layout.import;
            ui.rect(ix, iy, iw, ih, [0.14, 0.30, 0.22], screen);
            ui.text("Import", ix + 16.0, iy + 6.0, 1.0, [0.78, 0.96, 0.84], screen);
            let (cx, cy, cw, ch) = layout.cancel;
            ui.rect(cx, cy, cw, ch, [0.16, 0.19, 0.24], screen);
            ui.text("Cancel", cx + 14.0, cy + 6.0, 1.0, [0.88, 0.92, 0.96], screen);
        }
        if let Some(dialog) = &self.preset_dialog {
            let layout = preset_layout(state.width, state.height);
            let x = layout.x;
            let y = layout.y;
            let width = layout.width;
            let height = layout.height;
            let text_chars = |pixel_width: f32, scale: f32| -> usize {
                ((pixel_width / (scale * DIALOG_FONT_SCALE * 6.3)).floor() as usize).max(4)
            };
            let target_outfit = self.preset_target_is_outfit();
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title: String = "Load Preset"
                .chars()
                .take(text_chars(width - 84.0, 1.4))
                .collect();
            ui.text(&title, x + 16.0, y + 10.0, 1.4, [0.96, 0.96, 0.96], screen);
            ui.logo(x + width - 42.0, y + 6.0, 28.0, 28.0, screen);
            let target_text = if target_outfit {
                format!(
                    "Target: outfit '{}' -- applies preset sliders (game/body preset selects separately)",
                    self.session.set().name
                )
            } else if let Some(mannequin) = &self.mannequin {
                format!(
                    "Target: empty mannequin '{}' (game/body preset; current: {})",
                    mannequin.session.set().name,
                    mannequin.preset_name.as_deref().unwrap_or("body defaults")
                )
            } else {
                "Target: no mannequin loaded".to_owned()
            };
            let target_text: String = target_text
                .chars()
                .take(text_chars(width - 32.0, 0.92))
                .collect();
            ui.text(
                &target_text,
                x + 16.0,
                y + 34.0,
                0.92,
                [0.65, 0.72, 0.80],
                screen,
            );
            let (fx, fy, fw, fh) = layout.field;
            ui.rect(fx, fy, fw, fh, [0.055, 0.07, 0.09], screen);
            let field_chars = text_chars((fw - 10.0).max(20.0), 1.0);
            if dialog.filter.is_empty() {
                let placeholder: String = "(type to filter presets by name/set)"
                    .chars()
                    .take(field_chars)
                    .collect();
                ui.text(&placeholder, fx + 5.0, fy + 5.0, 1.0, [0.42, 0.48, 0.55], screen);
            } else {
                let mut shown: String = dialog
                    .filter
                    .chars()
                    .take(field_chars.saturating_sub(1))
                    .collect();
                shown.push('_');
                ui.text(&shown, fx + 5.0, fy + 5.0, 1.0, [1.0, 0.94, 0.78], screen);
            }
            let max_scroll = dialog.filtered.len().saturating_sub(layout.max_rows);
            let start = dialog.scroll.min(max_scroll);
            if dialog.filtered.is_empty() {
                let empty: String = if self.presets.is_empty() {
                    "no presets found in the project/BodySlide directories"
                } else {
                    "no presets match the filter"
                }
                .chars()
                .take(text_chars(width - 32.0, 0.98))
                .collect();
                ui.text(&empty, x + 16.0, layout.list_top, 0.98, [0.60, 0.68, 0.76], screen);
            } else {
                for row in 0..layout.max_rows {
                    let position = start + row;
                    let Some(candidate_index) = dialog.filtered.get(position).copied() else {
                        break;
                    };
                    let Some(preset) = self.presets.get(candidate_index) else {
                        continue;
                    };
                    let row_y = layout.list_top + row as f32 * layout.row_height;
                    let selected = position == dialog.selected;
                    if selected {
                        ui.rect(
                            x + 12.0,
                            row_y - 1.0,
                            width - 24.0,
                            layout.row_height - 2.0,
                            [0.20, 0.26, 0.34],
                            screen,
                        );
                    }
                    let current = if target_outfit {
                        self.preset_index == Some(candidate_index)
                    } else {
                        self.mannequin
                            .as_ref()
                            .and_then(|mannequin| mannequin.preset_name.as_deref())
                            .is_some_and(|name| name.eq_ignore_ascii_case(&preset.name))
                    };
                    let label = format!(
                        "{}[{}] {}  ({} value(s))",
                        if current { "* " } else { "  " },
                        preset.set,
                        preset.name,
                        preset.values.len()
                    );
                    let label: String = label
                        .chars()
                        .take(text_chars(width - 44.0, 0.96))
                        .collect();
                    ui.text(
                        &label,
                        x + 16.0,
                        row_y + 2.0,
                        0.96,
                        if selected {
                            [1.0, 0.94, 0.74]
                        } else if current {
                            [0.78, 0.90, 0.80]
                        } else {
                            [0.80, 0.86, 0.90]
                        },
                        screen,
                    );
                }
            }
            let info = if dialog.message.is_empty() {
                format!(
                    "{} preset(s) available{}",
                    self.presets.len(),
                    if dialog.filtered.len() != self.presets.len() {
                        format!(" ({} shown)", dialog.filtered.len())
                    } else {
                        String::new()
                    }
                )
            } else {
                dialog.message.clone()
            };
            let info: String = info.chars().take(text_chars(width - 32.0, 0.95)).collect();
            let info_color = if dialog.message.is_empty() {
                [0.60, 0.68, 0.76]
            } else {
                [1.0, 0.68, 0.52]
            };
            ui.text(&info, x + 16.0, y + height - 64.0, 0.95, info_color, screen);
            let (bx, by, bw, bh) = layout.browse;
            ui.rect(bx, by, bw, bh, [0.16, 0.22, 0.30], screen);
            ui.text("Browse...", bx + 12.0, by + 6.0, 1.0, [0.82, 0.90, 0.98], screen);
            let (lx, ly, lw, lh) = layout.load;
            ui.rect(lx, ly, lw, lh, [0.14, 0.30, 0.22], screen);
            ui.text("Load", lx + 16.0, ly + 6.0, 1.0, [0.78, 0.96, 0.84], screen);
            let (cx, cy, cw, ch) = layout.cancel;
            ui.rect(cx, cy, cw, ch, [0.16, 0.19, 0.24], screen);
            ui.text("Cancel", cx + 12.0, cy + 6.0, 1.0, [0.88, 0.92, 0.96], screen);
        }
        if let Some(dialog) = &self.set_dialog {
            let layout = preset_layout(state.width, state.height);
            let x = layout.x;
            let y = layout.y;
            let width = layout.width;
            let height = layout.height;
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            ui.rect(x, y, width, height, [0.11, 0.13, 0.17], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title = ui.fit_text("Load Body / Slider Set", width - 84.0, 1.4);
            ui.text(&title, x + 16.0, y + 10.0, 1.4, [0.96, 0.96, 0.96], screen);
            ui.logo(x + width - 42.0, y + 6.0, 28.0, 28.0, screen);
            let current = ui.fit_text(
                &format!(
                    "Current: {}  |  {} set(s) -- body sets first",
                    self.session.set().name,
                    dialog.entries.len()
                ),
                width - 32.0,
                0.92,
            );
            ui.text(
                &current,
                x + 16.0,
                y + 34.0,
                0.92,
                [0.66, 0.74, 0.82],
                screen,
            );
            let (fx, fy, fw, fh) = layout.field;
            ui.rect(fx, fy, fw, fh, [0.055, 0.07, 0.09], screen);
            if dialog.filter.is_empty() {
                let placeholder = ui.fit_text(
                    "(type to filter sets by name / folder; body sets first)",
                    fw - 10.0,
                    1.0,
                );
                ui.text(
                    &placeholder,
                    fx + 5.0,
                    fy + 5.0,
                    1.0,
                    [0.42, 0.48, 0.55],
                    screen,
                );
            } else {
                let shown = ui.fit_text(
                    &format!("{}_", dialog.filter),
                    fw - 10.0,
                    1.0,
                );
                ui.text(&shown, fx + 5.0, fy + 5.0, 1.0, [1.0, 0.94, 0.78], screen);
            }
            let max_scroll = dialog.filtered.len().saturating_sub(layout.max_rows);
            let start = dialog.scroll.min(max_scroll);
            if dialog.filtered.is_empty() {
                let empty = if dialog.entries.is_empty() {
                    "no slider sets found in the project/BodySlide directory"
                } else {
                    "no sets match the filter"
                };
                let empty = ui.fit_text(empty, width - 32.0, 0.98);
                ui.text(&empty, x + 16.0, layout.list_top, 0.98, [0.60, 0.68, 0.76], screen);
            } else {
                for row in 0..layout.max_rows {
                    let position = start + row;
                    let Some(candidate_index) = dialog.filtered.get(position).copied() else {
                        break;
                    };
                    let Some(entry) = dialog.entries.get(candidate_index) else {
                        continue;
                    };
                    let row_y = layout.list_top + row as f32 * layout.row_height;
                    let selected = position == dialog.selected;
                    if selected {
                        ui.rect(
                            x + 12.0,
                            row_y - 1.0,
                            width - 24.0,
                            layout.row_height - 2.0,
                            [0.20, 0.26, 0.34],
                            screen,
                        );
                    }
                    let current = entry.name.eq_ignore_ascii_case(&self.session.set().name);
                    let label = format!(
                        "{}[{}] {}  ({})  {} shape(s)",
                        if current { "* " } else { "  " },
                        if entry.is_body { "BODY" } else { "SET " },
                        entry.name,
                        entry.folder,
                        entry.shapes
                    );
                    let label = ui.fit_text(&label, width - 44.0, 0.96);
                    ui.text(
                        &label,
                        x + 16.0,
                        row_y + 2.0,
                        0.96,
                        if selected {
                            [1.0, 0.94, 0.74]
                        } else if current {
                            [0.78, 0.90, 0.80]
                        } else {
                            [0.80, 0.86, 0.90]
                        },
                        screen,
                    );
                }
            }
            let info = if dialog.message.is_empty() {
                format!(
                    "{} set(s) available{}",
                    dialog.entries.len(),
                    if dialog.filtered.len() != dialog.entries.len() {
                        format!(" ({} shown)", dialog.filtered.len())
                    } else {
                        String::new()
                    }
                )
            } else {
                dialog.message.clone()
            };
            let info = ui.fit_text(&info, width - 32.0, 0.95);
            ui.text(
                &info,
                x + 16.0,
                y + height - 64.0,
                0.95,
                if dialog.message.is_empty() {
                    [0.60, 0.68, 0.76]
                } else {
                    [1.0, 0.68, 0.52]
                },
                screen,
            );
            let (lx, ly, lw, lh) = layout.load;
            ui.rect(lx, ly, lw, lh, [0.14, 0.30, 0.22], screen);
            ui.text("Load", lx + 16.0, ly + 6.0, 1.0, [0.78, 0.96, 0.84], screen);
            let (cx, cy, cw, ch) = layout.cancel;
            ui.rect(cx, cy, cw, ch, [0.16, 0.19, 0.24], screen);
            ui.text("Cancel", cx + 12.0, cy + 6.0, 1.0, [0.88, 0.92, 0.96], screen);
        }
        if self.confirm_quit_open {
            ui.rect(0.0, 0.0, state.width, state.height, [0.025, 0.03, 0.045], screen);
            let width = (state.width - 100.0)
                .clamp(380.0, 560.0)
                .min((state.width - 12.0).max(280.0));
            let height = 150.0;
            let x = (state.width - width) * 0.5;
            let y = (state.height - height) * 0.5;
            ui.rect(x, y, width, height, [0.12, 0.14, 0.18], screen);
            ui.rect(x, y, width, 2.0, [0.35, 0.42, 0.50], screen);
            let title_chars = (((width - 32.0) / (1.45 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(10);
            let title: String = "Quit ModSmith Studio?".chars().take(title_chars).collect();
            ui.text(&title, x + 16.0, y + 14.0, 1.45, [0.96, 0.96, 0.96], screen);
            let detail_chars = (((width - 32.0) / (1.05 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(10);
            if self.edit_dirty {
                let detail: String = "There are unsaved mesh edits. They will be lost if you quit now."
                    .chars()
                    .take(detail_chars)
                    .collect();
                ui.text(&detail, x + 16.0, y + 44.0, 1.05, [1.0, 0.72, 0.50], screen);
            } else {
                let detail: String = "No unsaved mesh edits (sliders/presets are saved separately)."
                    .chars()
                    .take(detail_chars)
                    .collect();
                ui.text(&detail, x + 16.0, y + 44.0, 1.05, [0.72, 0.78, 0.84], screen);
            }
            let hint_chars = (((width - 32.0) / (1.15 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(10);
            let hint: String = "ENTER / Y = QUIT        ESC / N = CANCEL"
                .chars()
                .take(hint_chars)
                .collect();
            ui.text(&hint, x + 16.0, y + 92.0, 1.15, [0.85, 0.90, 0.95], screen);
            let note_chars = (((width - 32.0) / (0.95 * DIALOG_FONT_SCALE * 6.3)).floor()
                as usize)
                .max(10);
            let note: String = "(you can turn this confirmation off in File -> Settings)"
                .chars()
                .take(note_chars)
                .collect();
            ui.text(&note, x + 16.0, y + 118.0, 0.95, [0.55, 0.62, 0.68], screen);
        }
        ui.font_scale = 1.0;
    }

    fn active_dialog_panel(&self, width: f32, height: f32) -> Option<(f32, f32, f32, f32)> {
        let centered = |w: f32, h: f32| -> (f32, f32, f32, f32) {
            ((width - w) * 0.5, (height - h) * 0.5, w, h)
        };
        // Common overlays are rendered after workspace-specific modals.
        if self.prompt.is_some() {
            let w = (width - 80.0)
                .clamp(360.0, 720.0)
                .min((width - 12.0).max(260.0));
            let x = (width - w) * 0.5;
            let y = (height * 0.30).max(MENU_HEIGHT + 40.0);
            return Some((x, y, w, 128.0));
        }
        if self.games_dialog.is_some() {
            let l = games_dialog_layout(width, height);
            return Some((l.x, l.y, l.width, l.height));
        }
        if self.settings_open {
            let w = (width - 80.0)
                .clamp(420.0, 720.0)
                .min((width - 12.0).max(280.0));
            let h = (height - 60.0)
                .clamp(320.0, 580.0)
                .min((height - 12.0).max(240.0));
            return Some(centered(w, h));
        }
        if self.controls_open {
            let w = (width - 60.0)
                .clamp(520.0, 1180.0)
                .min((width - 12.0).max(300.0));
            let h = (height - 50.0)
                .clamp(420.0, 760.0)
                .min((height - 12.0).max(240.0));
            return Some(centered(w, h));
        }
        if self.batch_dialog.is_some() {
            let w = (width - 80.0)
                .clamp(440.0, 800.0)
                .min((width - 12.0).max(300.0));
            let h = (height - 60.0)
                .clamp(340.0, 430.0)
                .min((height - 12.0).max(280.0));
            return Some(centered(w, h));
        }
        if self.override_dialog.is_some() {
            return Some(override_dialog_layout(width, height));
        }
        if self.convert_dialog.is_some() {
            let w = (width - 70.0)
                .clamp(480.0, 880.0)
                .min((width - 12.0).max(300.0));
            let h = (height - 40.0)
                .clamp(400.0, 430.0)
                .min((height - 12.0).max(300.0));
            let x = ((width - w) * 0.5).max(0.0);
            let y = ((height - h) * 0.5).max(0.0);
            return Some((x, y, w, h));
        }
        if self.build_dialog.is_some() {
            let w = (width - 90.0)
                .clamp(440.0, 760.0)
                .min((width - 12.0).max(300.0));
            let h = (height - 60.0)
                .clamp(340.0, 400.0)
                .min((height - 12.0).max(280.0));
            return Some(centered(w, h));
        }
        if self.import_dialog.is_some() {
            let l = import_layout(width, height);
            return Some((l.x, l.y, l.width, l.height));
        }
        if self.preset_dialog.is_some() {
            let l = preset_layout(width, height);
            return Some((l.x, l.y, l.width, l.height));
        }
        if self.set_dialog.is_some() {
            let l = preset_layout(width, height);
            return Some((l.x, l.y, l.width, l.height));
        }
        if self.confirm_quit_open {
            let w = (width - 100.0)
                .clamp(380.0, 560.0)
                .min((width - 12.0).max(280.0));
            return Some(centered(w, 150.0));
        }
        // Workspace-specific dialogs.
        if self.collections_open {
            if let Some(dialog) = &self.collection_tools_dialog {
                let _ = dialog;
                let l = collection_tools_layout(width, height);
                return Some((l.x, l.y, l.width, l.height));
            }
            if self.collections_delete_confirm.is_some() {
                let w = (width - 110.0)
                    .clamp(360.0, 520.0)
                    .min((width - 12.0).max(280.0));
                return Some(centered(w, 130.0));
            }
            let l = collections_layout(width, height, self.collection_warning_lines().len());
            return Some((l.x, l.y, l.width, l.height));
        }
        if self.fomod_dialog.is_some() {
            let l = fomod_layout(width, height);
            return Some((l.x, l.y, l.width, l.height));
        }
        if self.nexus_dialog.is_some() {
            let l = nexus_layout(width, height);
            return Some((l.x, l.y, l.width, l.height));
        }
        if self.layout_dialog.is_some() {
            let l = archive_layout_dialog_layout(width, height);
            return Some((l.x, l.y, l.width, l.height));
        }
        if self.mods_confirm.is_some() {
            let w = (width - 100.0)
                .clamp(380.0, 560.0)
                .min((width - 12.0).max(280.0));
            return Some(centered(w, 140.0));
        }
        None
    }

    fn draw_dialog_close_button(
        &self,
        ui: &mut UiBuilder,
        state: &WindowState,
        screen: (f32, f32),
    ) {
        let Some((px, py, pw, ph)) = self.active_dialog_panel(state.width, state.height) else {
            return;
        };
        let (bx, by, bw, bh) = dialog_close_button_rect(px, py, pw, ph);
        ui.rect(bx, by, bw, bh, [0.30, 0.12, 0.12], screen);
        ui.rect(bx, by, bw, 1.0, [0.62, 0.26, 0.26], screen);
        ui.text("X", bx + 8.5, by + 3.0, 1.15, [1.0, 0.88, 0.84], screen);
    }

    fn handle_dialog_close_click(
        &mut self,
        x: f32,
        y: f32,
        state_width: f32,
        state_height: f32,
    ) -> bool {
        let Some((px, py, pw, ph)) = self.active_dialog_panel(state_width, state_height) else {
            return false;
        };
        let (bx, by, bw, bh) = dialog_close_button_rect(px, py, pw, ph);
        if x < bx || x > bx + bw || y < by || y > by + bh {
            return false;
        }
        self.close_active_dialog();
        true
    }

    fn close_active_dialog(&mut self) {
        if self.prompt.is_some() {
            self.prompt = None;
            return;
        }
        if self.games_dialog.is_some() {
            self.games_dialog = None;
            return;
        }
        if self.settings_open {
            self.capturing_binding = None;
            self.settings_open = false;
            self.save_settings();
            return;
        }
        if self.controls_open {
            self.controls_open = false;
            return;
        }
        if self.batch_dialog.is_some() {
            if !self
                .batch_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.busy)
            {
                self.batch_dialog = None;
                self.status = "batch build cancelled".to_owned();
            }
            return;
        }
        if self.override_dialog.is_some() {
            self.override_dialog = None;
            self.records_status = "override dialog cancelled".to_owned();
            return;
        }
        if self.convert_dialog.is_some() {
            self.convert_dialog = None;
            self.status = "convert cancelled".to_owned();
            return;
        }
        if self.build_dialog.is_some() {
            self.build_dialog = None;
            self.status = "build cancelled".to_owned();
            return;
        }
        if self.import_dialog.is_some() {
            self.import_dialog = None;
            self.status = "import cancelled".to_owned();
            return;
        }
        if self.preset_dialog.is_some() {
            self.preset_dialog = None;
            self.status = "load preset cancelled".to_owned();
            return;
        }
        if self.set_dialog.is_some() {
            self.set_dialog = None;
            self.status = "load body/set cancelled".to_owned();
            return;
        }
        if self.confirm_quit_open {
            self.confirm_quit_open = false;
            self.status = "quit cancelled".to_owned();
            return;
        }
        if self.collections_open {
            if self.collection_tools_dialog.is_some() {
                let busy = self
                    .collection_tools_dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.busy);
                let confirm = self
                    .collection_tools_dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.confirm);
                if confirm {
                    if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                        dialog.confirm = false;
                        dialog.message = "run cancelled".to_owned();
                    }
                } else if busy {
                    if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                        dialog.message = "tool is still running; wait for it to finish".to_owned();
                    }
                } else {
                    self.collection_tools_dialog = None;
                }
                return;
            }
            if let Some(path) = self.collections_delete_confirm.take() {
                let _ = path;
                self.collections_message = "delete cancelled".to_owned();
                return;
            }
            self.collections_open = false;
            self.collections_delete_confirm = None;
            return;
        }
        if self.fomod_dialog.is_some() {
            self.fomod_dialog = None;
            self.mods_status = "FOMOD configure cancelled".to_owned();
            return;
        }
        if self.nexus_dialog.is_some() {
            self.nexus_dialog = None;
            self.mods_status = "Nexus download cancelled".to_owned();
            return;
        }
        if self.layout_dialog.is_some() {
            self.layout_dialog = None;
            self.mods_status = "archive import cancelled".to_owned();
            return;
        }
        if self.mods_confirm.is_some() {
            self.mods_confirm = None;
        }
    }

    fn render(&mut self, state: &mut WindowState) {
        self.enforce_workspace_for_profile();
        self.ensure_material_dialog_swatches(state);
        let preview = self.prepare_material_preview(state);
        let (mvp, model) = if let Some(preview) = &preview {
            (preview.mvp, preview.model)
        } else {
            (self.compute_mvp(state), self.compute_model())
        };
        let uniforms = Uniforms { mvp: mvp.to_cols_array_2d(), model: model.to_cols_array_2d() };
        state.gpu.queue.write_buffer(&state.gpu.mesh.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
        let ui_vertices = self.build_ui(state);
        if ui_vertices.len() * std::mem::size_of::<UiVertex>() <= 8 * 1024 * 1024 {
            state.gpu.queue.write_buffer(&state.gpu.ui.buffer, 0, bytemuck::cast_slice(&ui_vertices));
        }
        let frame = match state.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(_) => return,
        };
        let view_tex = frame.texture.create_view(&Default::default());
        let mut encoder = state.gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("studio pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view_tex,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: WINDOW_BG[0] as f64,
                            g: WINDOW_BG[1] as f64,
                            b: WINDOW_BG[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &state.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&state.gpu.mesh.pipeline);
            if self.workspace == Workspace::Materials {
                if let Some(preview) = &preview {
                    let (rx, ry, rw, rh) = preview.rect;
                    let x0 = rx.max(0.0).round() as u32;
                    let y0 = ry.max(0.0).round() as u32;
                    let x1 = ((rx + rw).min(state.width)).max(0.0).round() as u32;
                    let y1 = ((ry + rh).min(state.height)).max(0.0).round() as u32;
                    let scissor_w = x1.saturating_sub(x0).min(state.config.width.saturating_sub(x0));
                    let scissor_h = y1.saturating_sub(y0).min(state.config.height.saturating_sub(y0));
                    if scissor_w > 0 && scissor_h > 0 {
                        pass.set_scissor_rect(x0, y0, scissor_w, scissor_h);
                        pass.set_vertex_buffer(0, state.preview_vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            state.preview_index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        for range in &preview.ranges {
                            let bind_group = match range.texture {
                                None => &state.gpu.mesh.bind_group,
                                Some(PreviewTexRef::Base(index)) => state
                                    .gpu
                                    .mesh
                                    .texture_bind_groups
                                    .get(index)
                                    .unwrap_or(&state.gpu.mesh.bind_group),
                                Some(PreviewTexRef::Extra(index)) => state
                                    .preview_texture_bind_groups
                                    .get(index)
                                    .unwrap_or(&state.gpu.mesh.bind_group),
                            };
                            pass.set_bind_group(0, bind_group, &[]);
                            pass.draw_indexed(
                                range.first_index..range.first_index + range.index_count,
                                0,
                                0..1,
                            );
                        }
                        pass.set_scissor_rect(
                            0,
                            0,
                            state.config.width,
                            state.config.height,
                        );
                    }
                }
            } else {
                pass.set_vertex_buffer(0, state.gpu.mesh.vertex_buffer.slice(..));
                pass.set_index_buffer(state.gpu.mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                if state.draw_ranges.is_empty() {
                    pass.set_bind_group(0, &state.gpu.mesh.bind_group, &[]);
                    pass.draw_indexed(0..state.gpu.mesh.index_count, 0, 0..1);
                } else {
                    for range in &state.draw_ranges {
                        let bind_group = range
                            .texture
                            .and_then(|index| state.gpu.mesh.texture_bind_groups.get(index))
                            .unwrap_or(&state.gpu.mesh.bind_group);
                        pass.set_bind_group(0, bind_group, &[]);
                        pass.draw_indexed(
                            range.first_index..range.first_index + range.index_count,
                            0,
                            0..1,
                        );
                    }
                }
            }
            pass.set_pipeline(&state.gpu.ui.pipeline);
            pass.set_bind_group(0, &state.gpu.ui.bind_group, &[]);
            pass.set_vertex_buffer(0, state.gpu.ui.buffer.slice(..));
            pass.draw(0..ui_vertices.len() as u32, 0..1);
        }
        state.gpu.queue.submit(Some(encoder.finish()));
        frame.present();
        state.rendered_frames += 1;
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        self.sync_mannequin();
        let (logo_width, logo_height, logo_rgba) = load_logo_rgba();
        let window_icon = Icon::from_rgba(logo_rgba, logo_width, logo_height).ok();
        let initial_size = self
            .args
            .window_size
            .as_deref()
            .and_then(parse_window_size)
            .or_else(|| {
                let monitor = event_loop.primary_monitor()?;
                let scale = monitor.scale_factor().max(0.5);
                let physical = monitor.size();
                let logical_width = physical.width as f64 / scale;
                let logical_height = physical.height as f64 / scale;
                Some((
                    (logical_width * 0.86).clamp(640.0, 1280.0),
                    (logical_height * 0.86).clamp(480.0, 800.0),
                ))
            })
            .unwrap_or((1060.0, 680.0));
        let attributes = Window::default_attributes()
            .with_title(format!("ModSmith Studio — {}", self.session.set().name))
            .with_window_icon(window_icon)
            .with_inner_size(LogicalSize::new(initial_size.0, initial_size.1));
        let window = Arc::new(event_loop.create_window(attributes).expect("create window"));
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance.create_surface(window.clone()).expect("create wayland surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
        }))
        .expect("no adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("studio window"),
            ..Default::default()
        }))
        .expect("request device");
        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
        };
        surface.configure(&device, &config);
        let (initial_vertices, initial_indices, initial_ranges) = self.mesh_data();
        let (mut max_vertices, mut max_indices) = self.session.max_mesh_counts();
        if let Some(mannequin) = &self.mannequin {
            let (extra_vertices, extra_indices) = mannequin.session.max_mesh_counts();
            max_vertices += extra_vertices;
            max_indices += extra_indices;
        }
        let gpu = create_gpu(
            device,
            queue,
            format,
            &initial_vertices,
            &initial_indices,
            max_vertices,
            max_indices,
            &self.font,
            &self.textures,
        );
        let depth = depth_texture(&gpu.device, config.width, config.height);
        let width = config.width as f32;
        let height = config.height as f32;
        let preview_vertex_capacity = 65536usize;
        let preview_index_capacity = 262144usize;
        let preview_vertex_buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("material preview vertices"),
            size: (preview_vertex_capacity * std::mem::size_of::<MeshVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let preview_index_buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("material preview indices"),
            size: (preview_index_capacity * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut state = WindowState {
            surface,
            window,
            config,
            depth,
            gpu,
            width,
            height,
            rendered_frames: 0,
            draw_ranges: initial_ranges,
            preview_vertex_buffer,
            preview_index_buffer,
            preview_vertex_capacity,
            preview_index_capacity,
            preview_uploaded_revision: 0,
            preview_texture_bind_groups: Vec::new(),
            _preview_texture_objects: Vec::new(),
            _preview_texture_views: Vec::new(),
        };
        self.apply_values_from_session(&mut state);
        if self.args.new_empty {
            self.args.new_empty = false;
            self.new_empty_outfit(&mut state);
        }
        if self.args.open_import {
            self.args.open_import = false;
            self.open_clothing_import_dialog();
        }
        if self.args.open_preset {
            self.args.open_preset = false;
            self.open_preset_dialog();
        }
        if self.args.open_nexus {
            self.args.open_nexus = false;
            self.open_nexus_dialog();
        }
        if self.args.open_batch {
            self.args.open_batch = false;
            self.open_batch_dialog();
        }
        if self.args.open_convert {
            self.args.open_convert = false;
            self.open_convert_dialog();
        }
        if self.args.open_materials {
            self.args.open_materials = false;
            self.open_material_swap_dialog();
        }
        if self.args.open_profile_export {
            self.args.open_profile_export = false;
            self.workspace = Workspace::Mods;
            self.open_export_profile_prompt();
        }
        if self.args.open_profile_import {
            self.args.open_profile_import = false;
            self.workspace = Workspace::Mods;
            self.open_import_profile_prompt();
        }
        if let Some(path) = self.args.open_archive.take() {
            self.workspace = Workspace::Mods;
            self.refresh_mods();
            self.begin_install_mod_archive(&path);
        }
        self.state = Some(state);
        if let Some(state) = &self.state {
            state.window.focus_window();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _window_id: WindowId, event: WindowEvent) {
        let Some(mut state) = self.state.take() else {
            return;
        };
        self.handle_window_event(event_loop, &mut state, event);
        self.state = Some(state);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.poll_play_result();
        self.poll_collections_result();
        self.poll_collection_tool_result();
        self.poll_nexus_result();
        self.poll_mod_update_result();
        self.poll_records_result();
        self.poll_batch_result();
        let now = Instant::now();
        let over_mod_list = if let Some(state) = &self.state {
            self.workspace == Workspace::Mods
                && !self.menu_open
                && !self.collections_open
                && self.import_dialog.is_none()
                && self.preset_dialog.is_none()
                && self.fomod_dialog.is_none()
                && self.mod_drag.is_none()
                && self.nexus_dialog.is_none()
                && self.layout_dialog.is_none()
                && self.mod_context.is_none()
                && self.profile_context.is_none()
                && self.mods_confirm.is_none()
                && self.prompt.is_none()
                && !self.settings_open
                && !self.confirm_quit_open
                && !self.controls_open
                && self.build_dialog.is_none()
                && self.convert_dialog.is_none()
                && self.cursor.x as f32 > self.mods_sidebar_width()
                && self.cursor.x as f32 <= state.width
                && (self.cursor.y as f32) >= self.mods_list_top(state.width)
                && (self.cursor.y as f32) < state.height - 30.0
        } else {
            false
        };
        if over_mod_list {
            if !self.mods_tooltip_hovering {
                self.mods_tooltip_hovering = true;
                self.mods_tooltip_until = Some(now + Duration::from_secs(2));
            }
        } else {
            self.mods_tooltip_hovering = false;
            self.mods_tooltip_until = None;
        }
        if self.mods_tooltip_until.is_some_and(|until| now >= until) {
            self.mods_tooltip_until = None;
        }
        if self.quit_requested {
            event_loop.exit();
            return;
        }
        let mod_drag_autoscroll = self.update_mod_drag_autoscroll(now);
        let collection_tool_active = self.collection_tool_hidden
            || self
                .collection_tools_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.busy);
        let batch_active = self
            .batch_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.busy);
        event_loop.set_control_flow(
            if collection_tool_active
                || mod_drag_autoscroll
                || batch_active
                || self.mod_update_busy
                || self.records_busy
            {
                winit::event_loop::ControlFlow::Poll
            } else {
                winit::event_loop::ControlFlow::Wait
            },
        );
        if let Some(state) = &self.state {
            state.window.request_redraw();
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.state = None;
    }
}

impl App {
    fn handle_window_event(&mut self, event_loop: &ActiveEventLoop, state: &mut WindowState, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.request_quit(),
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                let state = &mut *state;
                state.config.width = size.width;
                state.config.height = size.height;
                state.width = size.width as f32;
                state.height = size.height as f32;
                state.surface.configure(&state.gpu.device, &state.config);
                state.depth = depth_texture(&state.gpu.device, size.width, size.height);
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let previous = self.cursor;
                self.cursor = position;
                let cursor_x = position.x as f32;
                let mut drag_started = false;
                if self.workspace == Workspace::Mods
                    && let Some(drag) = self.mod_drag.as_mut()
                {
                    drag.pointer_x = position.x as f32;
                    drag.pointer_y = position.y as f32;
                    if !drag.dragging && (drag.pointer_y - drag.start_y).abs() > 5.0 {
                        drag.dragging = true;
                        drag_started = true;
                    }
                }
                if drag_started {
                    let rows_len = self.mods_display_rows().len();
                    let list_top = self.mods_list_top(state.width);
                    let visible = ((state.height - list_top - 34.0) / self.mod_row_height())
                        .floor()
                        .max(1.0) as usize;
                    let max_scroll = rows_len.saturating_sub(visible);
                    if let Some(drag) = self.mod_drag.as_mut() {
                        drag.max_scroll = max_scroll;
                        drag.last_scroll_at = None;
                    }
                }
                if self.workspace == Workspace::Mods {
                    if !self.mods_sidebar_pinned {
                        if self.mods_sidebar_peek {
                            if cursor_x > MODS_PANEL_WIDTH {
                                self.mods_sidebar_peek = false;
                            }
                        } else if cursor_x <= SIDEBAR_COLLAPSED_W {
                            self.mods_sidebar_peek = true;
                        }
                    }
                } else if self.workspace == Workspace::Studio && !self.studio_sidebar_pinned {
                    if self.studio_sidebar_peek {
                        if cursor_x > STUDIO_SIDEBAR_WIDTH {
                            self.studio_sidebar_peek = false;
                        }
                    } else if cursor_x <= SIDEBAR_COLLAPSED_W {
                        self.studio_sidebar_peek = true;
                    }
                }
                if self.right_pressed {
                    let dx = position.x - self.right_press_origin.0;
                    let dy = position.y - self.right_press_origin.1;
                    if dx * dx + dy * dy > 16.0 {
                        self.right_dragged = true;
                    }
                }
                if self.dragging_lasso && self.mode == Mode::Edit {
                    let point = (position.x as f32, position.y as f32);
                    if self
                        .lasso_points
                        .last()
                        .map(|last| (last.0 - point.0).abs() + (last.1 - point.1).abs() > 2.0)
                        .unwrap_or(true)
                    {
                        self.lasso_points.push(point);
                    }
                } else if self.dragging_brush_select && self.mode == Mode::Edit {
                    let st = &*state;
                    self.brush_select_at_cursor(st);
                } else if self.dragging_select {
                    if let Some((start, _)) = self.selection_box {
                        self.selection_box = Some((start, (position.x as f32, position.y as f32)));
                    }
                } else if self.dragging_edit {
                    let dx = (position.x - previous.x) as f32;
                    let dy = (position.y - previous.y) as f32;
                    self.apply_edit_drag(state, dx, dy);
                } else if self.dragging_paint && self.mode == Mode::Weights {
                    self.paint_at_cursor(state);
                } else if self.dragging_slider {
                    let x = position.x as f32;
                    let state = &mut *state;
                    if (TRACK_LEFT - 8.0..=TRACK_RIGHT + 8.0).contains(&x) {
                        let value = ((x - TRACK_LEFT) / (TRACK_RIGHT - TRACK_LEFT) * 100.0).clamp(0.0, 100.0).round();
                        self.set_current_value(self.selected, value);
                        self.apply_values_from_session(state);
                    }
                } else if self.dragging_mesh {
                    let dx = (position.x - previous.x) as f32;
                    let dy = (position.y - previous.y) as f32;
                    let speed = self.settings.rotate_speed;
                    self.yaw += dx * speed;
                    self.pitch = (self.pitch + dy * speed).clamp(-1.5, 1.5);
                } else if self.dragging_pan {
                    let dx = (position.x - previous.x) as f32;
                    let dy = (position.y - previous.y) as f32;
                    let scale = 0.0026 / self.zoom;
                    self.pan_x -= dx * scale;
                    self.pan_y += dy * scale;
                }
            }
            WindowEvent::MouseInput { state: button_state, button, .. } => {
                if button_state == ElementState::Released && self.mod_drag.is_some() {
                    if button == MouseButton::Left {
                        let st = &*state;
                        self.finish_mod_drag(st);
                    } else {
                        self.mod_drag = None;
                    }
                    return;
                }
                if button_state == ElementState::Pressed {
                    let x = self.cursor.x as f32;
                    let y = self.cursor.y as f32;
                    if button == MouseButton::Left
                        && self.handle_dialog_close_click(x, y, state.width, state.height)
                    {
                        return;
                    }
                    if self.layout_dialog.is_some() {
                        if button == MouseButton::Left {
                            self.handle_layout_dialog_click(x, y, state.width, state.height);
                        }
                        return;
                    }
                    if self.nexus_dialog.is_some() {
                        if button == MouseButton::Left {
                            self.handle_nexus_click(x, y, state);
                        }
                        return;
                    }
                    if self.preset_dialog.is_some() {
                        if button == MouseButton::Left {
                            self.handle_preset_click(x, y, state);
                        }
                        return;
                    }
                    if self.set_dialog.is_some() {
                        if button == MouseButton::Left {
                            self.handle_set_click(x, y, state);
                        }
                        return;
                    }
                    if self.import_dialog.is_some() {
                        if button == MouseButton::Left {
                            self.handle_import_click(x, y, state);
                        }
                        return;
                    }
                    if self.fomod_dialog.is_some() {
                        if button == MouseButton::Left {
                            self.handle_fomod_click(x, y, state.width, state.height);
                        }
                        return;
                    }
                    if self.collections_open {
                        if self.collection_tools_dialog.is_some() {
                            if button == MouseButton::Left {
                                self.handle_collection_tools_click(x, y, state.width, state.height);
                            }
                            return;
                        }
                        if button == MouseButton::Left {
                            self.handle_collections_click(x, y, state.width, state.height);
                        }
                        return;
                    }
                    if self.prompt.is_some() {
                        return;
                    }
                    if self.games_dialog.is_some() {
                        if button == MouseButton::Left {
                            self.handle_games_dialog_click(x, y, state.width, state.height);
                        }
                        return;
                    }
                    if self.batch_dialog.is_some() {
                        if button == MouseButton::Left {
                            self.handle_batch_dialog_click(x, y, state.width, state.height);
                        }
                        return;
                    }
                    if self.override_dialog.is_some() {
                        if button == MouseButton::Left {
                            self.handle_override_click(x, y, state);
                        }
                        return;
                    }
                    if self.settings_open || self.confirm_quit_open || self.controls_open || self.build_dialog.is_some() || self.convert_dialog.is_some() {
                        return;
                    }
                    if button == MouseButton::Left {
                        if y < MENU_HEIGHT {
                            if x <= FILE_BUTTON_WIDTH {
                                self.menu_open = !self.menu_open;
                            } else if self.studio_tools_available()
                                && (STUDIO_TAB_X..STUDIO_TAB_X + STUDIO_TAB_W).contains(&x)
                            {
                                self.workspace = Workspace::Studio;
                                self.menu_open = false;
                            } else if self.studio_tools_available()
                                && (MATERIALS_TAB_X..MATERIALS_TAB_X + MATERIALS_TAB_W).contains(&x)
                            {
                                self.menu_open = false;
                                if self.workspace != Workspace::Materials {
                                    self.open_material_swap_dialog();
                                }
                            } else if self.studio_tools_available()
                                && (RECORDS_TAB_X..RECORDS_TAB_X + RECORDS_TAB_W).contains(&x)
                            {
                                self.menu_open = false;
                                self.workspace = Workspace::Records;
                                self.records_search_active = false;
                                if !self.records_busy && self.records_index.is_none() {
                                    self.start_records_index();
                                }
                            } else if (MODS_TAB_X..MODS_TAB_X + MODS_TAB_W).contains(&x) {
                                self.workspace = Workspace::Mods;
                                if !self.mods_loaded {
                                    self.refresh_mods();
                                }
                                self.menu_open = false;
                            } else if self.studio_load_body_button_hit(x, y) {
                                self.menu_open = false;
                                self.open_set_dialog();
                                return;
                            } else {
                                self.menu_open = false;
                            }
                            return;
                        }
                        if self.menu_open {
                            let item = ((y - MENU_HEIGHT) / MENU_ITEM_HEIGHT).floor() as usize;
                            if x <= MENU_WIDTH && item < MenuAction::ALL.len() {
                                let action = MenuAction::ALL[item];
                                self.menu_open = false;
                                self.trigger_menu_action(action, state);
                            } else {
                                self.menu_open = false;
                            }
                            return;
                        }
                    } else if self.menu_open {
                        self.menu_open = false;
                    }
                    if self.workspace == Workspace::Records {
                        if button == MouseButton::Left {
                            self.handle_records_click(x, y, state);
                        }
                        return;
                    }
                    if self.workspace == Workspace::Materials {
                        if button == MouseButton::Left {
                            self.handle_material_dialog_click(x, y, state);
                        }
                        return;
                    }
                    if self.workspace == Workspace::Mods && self.profile_context.is_some() {
                        self.handle_profile_context_click(x, y, state.width, state.height);
                        return;
                    }
                    if self.workspace == Workspace::Mods && self.mod_context.is_some() {
                        self.handle_mod_context_click(x, y, state.width, state.height);
                        return;
                    }
                    if button == MouseButton::Left && self.studio_preset_button_hit(x, y) {
                        self.open_preset_dialog();
                        return;
                    }
                    if button == MouseButton::Left
                        && self.studio_batch_button_hit(x, y, state.width, state.height)
                    {
                        self.open_batch_dialog();
                        return;
                    }
                    if button == MouseButton::Left && self.sidebar_pin_hit(x, y) {
                        if self.workspace == Workspace::Mods {
                            self.mods_sidebar_pinned = !self.mods_sidebar_pinned;
                            self.mods_sidebar_peek = false;
                            self.mods_status = if self.mods_sidebar_pinned {
                                "profiles sidebar pinned open".to_owned()
                            } else {
                                "profiles sidebar unpinned (hover left edge to open)".to_owned()
                            };
                        } else {
                            self.studio_sidebar_pinned = !self.studio_sidebar_pinned;
                            self.studio_sidebar_peek = false;
                            self.status = if self.studio_sidebar_pinned {
                                "studio sidebar pinned open".to_owned()
                            } else {
                                "studio sidebar unpinned (hover left edge to open)".to_owned()
                            };
                        }
                        return;
                    }
                    if self.workspace == Workspace::Mods {
                        if self.collections_busy {
                            self.mods_status =
                                "collection install is running in the background; wait before changing mods"
                                    .to_owned();
                            return;
                        }
                        if self.mods_confirm.is_some() {
                            return;
                        }
                        if button == MouseButton::Right {
                            if self.mod_search_active {
                                self.mod_search_active = false;
                            }
                            if self.mods_sidebar_expanded() && x <= MODS_PANEL_WIDTH && y >= LIST_TOP - 8.0 {
                                let row = ((y - (LIST_TOP - 8.0)) / self.profile_row_height()).floor();
                                if row >= 0.0 {
                                    let index = row as usize;
                                    if let Some(profile) = self.profiles.get(index) {
                                        self.profile_context = Some(ProfileContextMenu {
                                            profile_name: profile.name.clone(),
                                            x,
                                            y,
                                        });
                                    }
                                }
                                return;
                            }
                            let list_top = self.mods_list_top(state.width);
                            if x > self.mods_sidebar_width() && y >= list_top {
                                let row = ((y - list_top) / self.mod_row_height()).floor() as usize;
                                let index = self.mod_scroll + row;
                                let rows_list = self.mods_display_rows();
                                if let Some(ModsRow::Mod { record, .. }) = rows_list.get(index) {
                                    self.selected_mod = Some(record.id.clone());
                                    self.mod_context = Some(ModContextMenu {
                                        mod_id: record.id.clone(),
                                        x,
                                        y,
                                        category_submenu: false,
                                    });
                                }
                            }
                            return;
                        }
                        if button == MouseButton::Left {
                            if hit_rect(x, y, self.mods_search_rect(state.width)) {
                                self.mod_search_active = true;
                                self.update_mod_search_status();
                                return;
                            }
                            if self.mod_search_active {
                                self.mod_search_active = false;
                            }
                            if self.mods_sidebar_expanded() && x <= MODS_PANEL_WIDTH {
                                let row = ((y - (LIST_TOP - 8.0)) / self.profile_row_height()).floor();
                                if y >= LIST_TOP - 8.0 && row >= 0.0 {
                                    let index = row as usize;
                                    if index < self.profiles.len() {
                                        let row_y = LIST_TOP - 8.0 + index as f32 * self.profile_row_height();
                                        let (bx, by, bw, bh) = self.profile_play_rect(row_y);
                                        if x >= bx && x <= bx + bw && y >= by && y <= by + bh {
                                            let name = self.profiles[index].name.clone();
                                            self.play_profile(&name);
                                            return;
                                        }
                                        self.selected_profile = index;
                                        self.selected_mod = None;
                                        self.mod_scroll = 0;
                                        self.remember_selected_profile();
                                        self.refresh_mod_order_edges();
                                    }
                                }
                            } else if let Some(button) = self
                                .mods_button_rects(state.width)
                                .into_iter()
                                .find(|(_, rx, ry, rw, rh)| {
                                    x >= *rx && x <= *rx + *rw && y >= *ry && y <= *ry + *rh
                                })
                            {
                                match button.0 {
                                    0 => self.refresh_mods(),
                                    1 => self.deploy_profile(),
                                    2 => self.mods_confirm = Some(ModsConfirm::Purge),
                                    3 => self.sync_plugins_profile(),
                                    4 => {
                                        let default = if let Ok(home) = std::env::var("HOME") {
                                            format!("{home}/Downloads/")
                                        } else {
                                            String::new()
                                        };
                                        self.prompt = Some(Prompt {
                                            title: "Install mod archive".to_owned(),
                                            hint: "Path to .zip / .7z / .rar (FOMOD defaults are applied automatically)".to_owned(),
                                            value: default,
                                            action: PromptAction::InstallMod,
                                            secret: false,
                                        });
                                        self.menu_open = false;
                                    }
                                    5 => {
                                        self.prompt = Some(Prompt {
                                            title: "Create profile".to_owned(),
                                            hint: "Format: <name> [game]  (game defaults to fo4; e.g. 'mymods fo4')".to_owned(),
                                            value: "newprofile fo4".to_owned(),
                                            action: PromptAction::NewProfile,
                                            secret: false,
                                        });
                                        self.menu_open = false;
                                    }
                                    6 => {
                                        self.settings.mods_group_by_category = !self.settings.mods_group_by_category;
                                        self.save_settings();
                                        self.mod_scroll = 0;
                                        self.mods_status = if self.settings.mods_group_by_category {
                                            "view: mods grouped by category".to_owned()
                                        } else {
                                            "view: mods sorted by load order".to_owned()
                                        };
                                    }
                                    7 => self.open_collections_dialog(),
                                    8 => self.open_nexus_dialog(),
                                    9 => {
                                        self.open_material_swap_dialog();
                                    }
                                    10 => self.open_export_profile_prompt(),
                                    11 => self.open_import_profile_prompt(),
                                    _ => {}
                                }
                            } else if y >= self.mods_list_top(state.width) {
                                let row = ((y - self.mods_list_top(state.width)) / self.mod_row_height()).floor() as usize;
                                let index = self.mod_scroll + row;
                                let rows_list = self.mods_display_rows();
                                match rows_list.get(index) {
                                    Some(ModsRow::Mod { record, enabled, .. }) => {
                                        let mod_id = record.id.clone();
                                        let mod_name = record.name.clone();
                                        let drag_enabled = *enabled;
                                        let category = self.mod_category_label(record).to_owned();
                                        let panel = self.mods_sidebar_width();
                                        self.selected_mod = Some(mod_id.clone());
                                        if mod_checkbox_hit(x, panel) {
                                            self.toggle_mod(&mod_id);
                                        } else {
                                            self.mods_status = format!(
                                                "selected mod '{}' ({}) -- click [x] to toggle, drag to reorder, right-click for actions",
                                                mod_name, mod_id
                                            );
                                            if drag_enabled {
                                                self.mods_tooltip_until = None;
                                                self.mod_drag = Some(ModDragState {
                                                    mod_id,
                                                    mod_name,
                                                    category,
                                                    start_y: y,
                                                    pointer_x: x,
                                                    pointer_y: y,
                                                    dragging: false,
                                                    max_scroll: 0,
                                                    last_scroll_at: None,
                                                });
                                            }
                                        }
                                    }
                                    Some(ModsRow::Header { category, .. }) => {
                                        let category = category.clone();
                                        let collapsed = self.toggle_category_collapsed(&category);
                                        self.mods_status = if collapsed {
                                            format!("category collapsed: {category}")
                                        } else {
                                            format!("category expanded: {category}")
                                        };
                                    }
                                    None => {}
                                }
                            }
                        }
                        return;
                    }
                    if self.mods_confirm.is_some() {
                        return;
                    }
                    if button == MouseButton::Left
                        && self.layers_open
                        && self.layer_click(x, y, state.width)
                    {
                        self.apply_values_from_session(state);
                        return;
                    }
                    if button == MouseButton::Right && x > self.studio_sidebar_width() {
                        self.right_pressed = true;
                        self.right_press_origin = (self.cursor.x, self.cursor.y);
                        self.right_dragged = false;
                    }
                    if self.mode == Mode::Edit {
                        if button == MouseButton::Left {
                            let tools = [
                                EditTool::Select,
                                EditTool::Move,
                                EditTool::Inflate,
                                EditTool::Deflate,
                                EditTool::Smooth,
                                EditTool::Lasso,
                                EditTool::Brush,
                                EditTool::Flatten,
                                EditTool::Pinch,
                            ];
                            let pad = 4.0f32;
                            let gap = 3.0f32;
                            let button_width = (self.studio_sidebar_width()
                                - pad * 2.0
                                - gap * (EDIT_TOOL_COLS as f32 - 1.0))
                                / EDIT_TOOL_COLS as f32;
                            if x <= self.studio_sidebar_width()
                                && (EDIT_TOOLS_Y
                                    ..=EDIT_TOOLS_Y + 2.0 * EDIT_TOOL_HEIGHT + EDIT_TOOL_GAP)
                                    .contains(&y)
                            {
                                let row = ((y - EDIT_TOOLS_Y)
                                    / (EDIT_TOOL_HEIGHT + EDIT_TOOL_GAP))
                                    .floor() as usize;
                                let row_y = EDIT_TOOLS_Y
                                    + row as f32 * (EDIT_TOOL_HEIGHT + EDIT_TOOL_GAP);
                                if y <= row_y + EDIT_TOOL_HEIGHT {
                                    let col = (((x - pad) / (button_width + gap)).floor()
                                        as usize)
                                        .min(EDIT_TOOL_COLS - 1);
                                    let index = row * EDIT_TOOL_COLS + col;
                                    if index < tools.len() {
                                        self.edit_tool = tools[index];
                                        self.status = format!("tool {}", self.edit_tool.label());
                                    } else if index == 9 {
                                        self.delete_selected_vertices(state);
                                    } else if index == 10 {
                                        self.conform_to_mannequin(state);
                                    }
                                }
                            } else if x <= self.studio_sidebar_width() && y >= EDIT_LIST_TOP {
                                let row = ((y - EDIT_LIST_TOP) / ROW_HEIGHT).floor() as usize;
                                let shape_index = self.scroll + row;
                                if let Some(shape) = self.session.set().shapes.get(shape_index) {
                                    let name = shape.name.clone();
                                    self.set_edit_shape(&name);
                                    let st = &mut *state;
                                    self.apply_values_from_session(st);
                                }
                            } else if x > self.studio_sidebar_width() {
                                match self.edit_tool {
                                    EditTool::Select => {
                                        self.selection_additive = self.modifiers.shift_key();
                                        self.selection_subtractive = self.modifiers.control_key();
                                        self.dragging_select = true;
                                        self.selection_box = Some(((x, y), (x, y)));
                                    }
                                    EditTool::Lasso => {
                                        self.selection_additive = self.modifiers.shift_key();
                                        self.selection_subtractive = self.modifiers.control_key();
                                        self.dragging_lasso = true;
                                        self.lasso_points = vec![(x, y)];
                                        self.status = "lasso: drag a loop around vertices (Shift add / Ctrl subtract)".to_owned();
                                    }
                                    EditTool::Brush => {
                                        self.brush_select_subtract = self.modifiers.shift_key()
                                            || self.modifiers.control_key();
                                        if !self.brush_select_subtract {
                                            self.edit_selection.clear();
                                        }
                                        self.dragging_brush_select = true;
                                        let st = &*state;
                                        self.brush_select_at_cursor(st);
                                        self.status = format!(
                                            "brush select ({:.0}px): drag to {} vertices; [ / ] radius",
                                            self.brush_radius,
                                            if self.brush_select_subtract { "remove" } else { "add" }
                                        );
                                    }
                                    EditTool::Move | EditTool::Inflate | EditTool::Deflate => {
                                        if self.edit_selection.is_empty() {
                                            self.status = "select vertices first (tool 1: drag a box, 6 lasso, 7 brush)".to_owned();
                                        } else {
                                            self.dragging_edit = true;
                                            self.edit_drag_offsets.clear();
                                        }
                                    }
                                    EditTool::Smooth => self.apply_smooth_tool(state),
                                    EditTool::Flatten => self.apply_flatten_tool(state),
                                    EditTool::Pinch => self.apply_pinch_tool(state),
                                }
                            }
                        } else if button == MouseButton::Right && x > self.studio_sidebar_width() {
                            self.dragging_mesh = true;
                        } else if button == MouseButton::Middle && x > self.studio_sidebar_width() {
                            self.dragging_pan = true;
                        }
                    } else if self.mode == Mode::Weights {
                        if button == MouseButton::Left {
                            if x <= self.studio_sidebar_width() && y >= LIST_TOP {
                                let row = ((y - LIST_TOP) / ROW_HEIGHT).floor() as usize;
                                let index = self.scroll + row;
                                let bone_count = self
                                    .editor
                                    .as_ref()
                                    .map(|e| e.bones().len())
                                    .unwrap_or(0);
                                if index < bone_count {
                                    self.paint_bone = index;
                                    let st = &mut *state;
                                    self.apply_values_from_session(st);
                                }
                            } else if x > self.studio_sidebar_width() {
                                self.dragging_paint = true;
                                self.paint_at_cursor(state);
                            }
                        } else if button == MouseButton::Right && x > self.studio_sidebar_width() {
                            self.dragging_mesh = true;
                        } else if button == MouseButton::Middle && x > self.studio_sidebar_width() {
                            self.dragging_pan = true;
                        }
                    } else if (button == MouseButton::Middle || button == MouseButton::Right)
                        && x > self.studio_sidebar_width()
                    {
                        self.dragging_pan = true;
                    } else if button == MouseButton::Left && x <= self.studio_sidebar_width() && y >= LIST_TOP {
                        let row = ((y - LIST_TOP) / ROW_HEIGHT).floor() as usize;
                        let index = self.scroll + row;
                        if index < self.session.slider_count() {
                            self.selected = index;
                            if x >= TRACK_LEFT - 8.0 {
                                self.push_history();
                                self.dragging_slider = true;
                                let value = ((x - TRACK_LEFT) / (TRACK_RIGHT - TRACK_LEFT) * 100.0).clamp(0.0, 100.0).round();
                                self.set_current_value(self.selected, value);
                            }
                            let st = &mut *state;
                            self.apply_values_from_session(st);
                        }
                    } else if button == MouseButton::Left && x > self.studio_sidebar_width() {
                        self.dragging_mesh = true;
                    }
                } else {
                    if button == MouseButton::Right && self.right_pressed {
                        let toggle = !self.right_dragged
                            && self.cursor.x as f32 > self.studio_sidebar_width();
                        self.right_pressed = false;
                        self.right_dragged = false;
                        if toggle {
                            self.layers_open = !self.layers_open;
                        }
                    }
                    if self.dragging_lasso {
                        self.finish_lasso_selection(state);
                    }
                    if self.dragging_brush_select {
                        self.dragging_brush_select = false;
                        self.brush_select_subtract = false;
                        self.status = format!(
                            "brush selected {} vertex/vertices on {}",
                            self.edit_selection.len(),
                            self.edit_shape
                        );
                        self.apply_values_from_session(state);
                    }
                    if self.dragging_select {
                        self.finish_selection_box(state);
                    }
                    if self.dragging_edit {
                        let offsets: Vec<(u16, glam::Vec3)> = self
                            .edit_drag_offsets
                            .iter()
                            .map(|(index, delta)| (*index, *delta))
                            .collect();
                        self.edit_drag_offsets.clear();
                        if !offsets.is_empty() {
                            self.edit_undo.push(EditAction {
                                shape: self.edit_shape.clone(),
                                offsets,
                            });
                            self.edit_redo.clear();
                            self.status = format!("edited {}", self.edit_shape);
                        }
                    }
                    self.dragging_slider = false;
                    self.dragging_paint = false;
                    self.dragging_mesh = false;
                    self.dragging_pan = false;
                    self.dragging_select = false;
                    self.dragging_lasso = false;
                    self.dragging_brush_select = false;
                    self.dragging_edit = false;
                    if self.edit_selection.is_empty() {
                        self.selection_additive = false;
                        self.selection_subtractive = false;
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 40.0,
                };
                if self.layout_dialog.is_some() || self.games_dialog.is_some() {
                    return;
                }
                if self.override_dialog.is_some() {
                    return;
                }
                if self.workspace == Workspace::Records {
                    self.handle_records_wheel(
                        dy,
                        state.width,
                        state.height,
                        self.cursor.x as f32,
                        self.cursor.y as f32,
                    );
                    return;
                }
                if self.workspace == Workspace::Materials {
                    let layout = material_dialog_layout(state.width, state.height);
                    let x = self.cursor.x as f32;
                    let y = self.cursor.y as f32;
                    if let Some(dialog) = self.material_dialog.as_mut() {
                        let in_rect = |rect: (f32, f32, f32, f32)| {
                            x >= rect.0 && x <= rect.0 + rect.2 && y >= rect.1 && y <= rect.1 + rect.3
                        };
                        if in_rect(layout.library_rect) {
                            let max_scroll = dialog.filtered.len().saturating_sub(layout.library_rows);
                            if dy < 0.0 {
                                dialog.library_scroll = (dialog.library_scroll + 3).min(max_scroll);
                            } else if dy > 0.0 {
                                dialog.library_scroll = dialog.library_scroll.saturating_sub(3);
                            }
                        } else if in_rect(layout.slots_rect) {
                            let max_scroll = dialog.slots.len().saturating_sub(layout.slots_rows);
                            if dy < 0.0 {
                                dialog.slot_scroll = (dialog.slot_scroll + 1).min(max_scroll);
                            } else if dy > 0.0 {
                                dialog.slot_scroll = dialog.slot_scroll.saturating_sub(1);
                            }
                        }
                    }
                    return;
                }
                if self.nexus_dialog.is_some() {
                    let layout = nexus_layout(state.width, state.height);
                    if let Some(dialog) = self.nexus_dialog.as_mut() {
                        let max_scroll = dialog.files.len().saturating_sub(layout.max_rows);
                        if dy < 0.0 {
                            dialog.scroll = (dialog.scroll + 3).min(max_scroll);
                        } else if dy > 0.0 {
                            dialog.scroll = dialog.scroll.saturating_sub(3);
                        }
                    }
                    return;
                }
                if self.preset_dialog.is_some() {
                    let layout = preset_layout(state.width, state.height);
                    if let Some(dialog) = self.preset_dialog.as_mut() {
                        let max_scroll = dialog.filtered.len().saturating_sub(layout.max_rows);
                        if dy < 0.0 {
                            dialog.scroll = (dialog.scroll + 3).min(max_scroll);
                        } else if dy > 0.0 {
                            dialog.scroll = dialog.scroll.saturating_sub(3);
                        }
                    }
                    return;
                }
                if self.set_dialog.is_some() {
                    let layout = preset_layout(state.width, state.height);
                    if let Some(dialog) = self.set_dialog.as_mut() {
                        let max_scroll = dialog.filtered.len().saturating_sub(layout.max_rows);
                        if dy < 0.0 {
                            dialog.scroll = (dialog.scroll + 3).min(max_scroll);
                        } else if dy > 0.0 {
                            dialog.scroll = dialog.scroll.saturating_sub(3);
                        }
                    }
                    return;
                }
                if self.import_dialog.is_some() {
                    let layout = import_layout(state.width, state.height);
                    if let Some(dialog) = self.import_dialog.as_mut() {
                        let max_scroll = dialog.filtered.len().saturating_sub(layout.max_rows);
                        if dy < 0.0 {
                            dialog.scroll = (dialog.scroll + 3).min(max_scroll);
                        } else if dy > 0.0 {
                            dialog.scroll = dialog.scroll.saturating_sub(3);
                        }
                    }
                    return;
                }
                if self.fomod_dialog.is_some() {
                    let layout = fomod_layout(state.width, state.height);
                    if let Some(dialog) = self.fomod_dialog.as_mut() {
                        let rows = fomod_rows(dialog);
                        let max_scroll = rows.len().saturating_sub(layout.max_rows);
                        if dy < 0.0 {
                            dialog.scroll = (dialog.scroll + 3).min(max_scroll);
                        } else if dy > 0.0 {
                            dialog.scroll = dialog.scroll.saturating_sub(3);
                        }
                    }
                    return;
                }
                if self.collections_open {
                    if self.collection_tools_dialog.is_some() {
                        if let Some(dialog) = self.collection_tools_dialog.as_mut()
                            && !dialog.busy
                            && !dialog.tools.is_empty()
                        {
                            if dy < 0.0 {
                                dialog.selected =
                                    (dialog.selected + 1).min(dialog.tools.len() - 1);
                            } else if dy > 0.0 {
                                dialog.selected = dialog.selected.saturating_sub(1);
                            }
                            dialog.confirm = false;
                            dialog.message = format!("selected '{}'", dialog.tools[dialog.selected].name);
                        }
                        return;
                    }
                    let layout = collections_layout(state.width, state.height, self.collection_warning_lines().len());
                    let max_scroll = self
                        .collections_downloads
                        .len()
                        .saturating_sub(layout.max_rows);
                    if dy < 0.0 {
                        self.collections_scroll = (self.collections_scroll + 3).min(max_scroll);
                    } else if dy > 0.0 {
                        self.collections_scroll = self.collections_scroll.saturating_sub(3);
                    }
                    return;
                }
                if self.controls_open {
                    if dy < 0.0 {
                        self.controls_scroll = self.controls_scroll.saturating_add(((-dy).ceil() as usize).max(1));
                    } else if dy > 0.0 {
                        self.controls_scroll = self.controls_scroll.saturating_sub((dy.ceil() as usize).max(1));
                    }
                    return;
                }
                if self.prompt.is_some() || self.settings_open || self.confirm_quit_open || self.build_dialog.is_some() || self.batch_dialog.is_some() || self.convert_dialog.is_some() {
                    return;
                }
                if self.workspace == Workspace::Mods {
                    if self.mods_confirm.is_some() {
                        return;
                    }
                    let list_len = self.mods_display_rows().len();
                    let visible = ((state.height - self.mods_list_top(state.width) - 34.0) / self.mod_row_height()).floor().max(1.0) as usize;
                    let max_scroll = list_len.saturating_sub(visible);
                    if dy < 0.0 {
                        self.mod_scroll = (self.mod_scroll + 3).min(max_scroll);
                    } else if dy > 0.0 {
                        self.mod_scroll = self.mod_scroll.saturating_sub(3);
                    }
                    return;
                }
                if self.cursor.x as f32 > self.studio_sidebar_width() {
                    if self.mode == Mode::Edit && !self.modifiers.alt_key() {
                        if dy != 0.0 {
                            let step = self.one_pixel_step(state)
                                * self.settings.nudge_pixels_per_wheel_notch;
                            self.nudge_selected(state, dy * step);
                        }
                        return;
                    }
                    let factor = if dy > 0.0 { 1.1 } else if dy < 0.0 { 0.9 } else { 1.0 };
                    self.zoom = (self.zoom * factor).clamp(0.25, 6.0);
                    return;
                }
                let step = 3usize;
                if dy < 0.0 {
                    self.scroll = self.scroll.saturating_add(step);
                } else if dy > 0.0 {
                    self.scroll = self.scroll.saturating_sub(step);
                }
                let st = &*state;
                self.update_scroll(st);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                let key = event.logical_key.clone();
                if self.override_dialog.is_some() {
                    self.handle_override_key(&key);
                    return;
                }
                if self.confirm_quit_open {
                    if matches!(&key, Key::Named(NamedKey::Escape))
                        || key_is(&key, "n")
                    {
                        self.confirm_quit_open = false;
                        self.status = "quit cancelled".to_owned();
                    } else if matches!(&key, Key::Named(NamedKey::Enter)) || key_is(&key, "y") {
                        event_loop.exit();
                    }
                    return;
                }
                if self.layout_dialog.is_some() {
                    match &key {
                        Key::Named(NamedKey::Escape) => {
                            self.layout_dialog = None;
                            self.mods_status = "archive import cancelled".to_owned();
                        }
                        Key::Named(NamedKey::Enter) => self.execute_layout_dialog(),
                        Key::Named(NamedKey::ArrowUp) => self.move_layout_selection(false),
                        Key::Named(NamedKey::ArrowDown) => self.move_layout_selection(true),
                        _ => {}
                    }
                    return;
                }
                if self.prompt.is_some() {
                    self.handle_prompt_key(&key, state);
                    return;
                }
                if self.prompt.is_none() && self.games_dialog.is_some() {
                    match &key {
                        Key::Named(NamedKey::Escape) => {
                            self.games_dialog = None;
                        }
                        Key::Named(NamedKey::ArrowUp) => {
                            if let Some(dialog) = self.games_dialog.as_mut() {
                                dialog.selected = dialog.selected.saturating_sub(1);
                                if let Some(row) = dialog.rows.get(dialog.selected) {
                                    dialog.message =
                                        format!("selected '{}' ({})", row.name, row.id);
                                }
                            }
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            if let Some(dialog) = self.games_dialog.as_mut() {
                                dialog.selected = (dialog.selected + 1)
                                    .min(dialog.rows.len().saturating_sub(1));
                                if let Some(row) = dialog.rows.get(dialog.selected) {
                                    dialog.message =
                                        format!("selected '{}' ({})", row.name, row.id);
                                }
                            }
                        }
                        Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => {
                            self.toggle_selected_game_managed();
                        }
                        Key::Character(text) if text == " " => {
                            self.toggle_selected_game_managed();
                        }
                        Key::Character(text) if text.eq_ignore_ascii_case("p") => {
                            self.open_selected_game_path_prompt();
                        }
                        Key::Character(text)
                            if text.eq_ignore_ascii_case("c")
                                || text.eq_ignore_ascii_case("d") =>
                        {
                            self.clear_selected_game_path();
                        }
                        _ => {}
                    }
                    return;
                }
                if self.workspace == Workspace::Records {
                    self.handle_records_key(&key, state.height);
                    return;
                }
                if self.workspace == Workspace::Materials {
                    if self.menu_open {
                        if matches!(&key, Key::Named(NamedKey::Escape)) {
                            self.menu_open = false;
                        }
                        return;
                    }
                    if self.modifiers.control_key() {
                        let lower = match &key {
                            Key::Character(text) => text.to_ascii_lowercase(),
                            _ => String::new(),
                        };
                        match lower.as_str() {
                            "q" => self.request_quit(),
                            "m" => {
                                self.open_material_swap_dialog();
                            }
                            "1" => {
                                self.workspace = Workspace::Mods;
                                if !self.mods_loaded {
                                    self.refresh_mods();
                                }
                            }
                            "2" if self.studio_tools_available() => {
                                self.workspace = Workspace::Studio;
                            }
                            _ => {}
                        }
                        return;
                    }
                    if self.material_dialog.is_some() {
                        self.handle_material_dialog_key(&key, state);
                    } else if matches!(&key, Key::Named(NamedKey::Escape)) {
                        self.workspace = Workspace::Studio;
                    }
                    return;
                }
                if self.nexus_dialog.is_some() {
                    match &key {
                        Key::Named(NamedKey::Escape) => {
                            self.nexus_dialog = None;
                            self.mods_status = "Nexus download cancelled".to_owned();
                        }
                        Key::Named(NamedKey::Enter) => {
                            let (is_link, has_files) = self
                                .nexus_dialog
                                .as_ref()
                                .map(|dialog| {
                                    (
                                        dialog.input.trim().starts_with("nxm://"),
                                        !dialog.files.is_empty(),
                                    )
                                })
                                .unwrap_or((false, false));
                            if is_link || has_files {
                                self.start_nexus_download();
                            } else {
                                self.start_nexus_fetch();
                            }
                        }
                        Key::Named(NamedKey::ArrowUp) => self.move_nexus_selection(state, false),
                        Key::Named(NamedKey::ArrowDown) => self.move_nexus_selection(state, true),
                        Key::Named(NamedKey::Tab) => self.start_nexus_fetch(),
                        Key::Named(NamedKey::Backspace) => {
                            if let Some(dialog) = self.nexus_dialog.as_mut() {
                                dialog.input.pop();
                                dialog.files.clear();
                                dialog.selected = 0;
                                dialog.scroll = 0;
                                dialog.message.clear();
                            }
                        }
                        Key::Character(_)
                            if self.modifiers.control_key() && key_is(&key, "v") =>
                        {
                            match read_clipboard_text() {
                                Ok(text) => {
                                    if let Some(dialog) = self.nexus_dialog.as_mut() {
                                        dialog.input.push_str(text.trim());
                                        dialog.files.clear();
                                        dialog.selected = 0;
                                        dialog.scroll = 0;
                                        dialog.message.clear();
                                    }
                                }
                                Err(error) => self.mods_status = error,
                            }
                        }
                        Key::Character(text)
                            if !self.modifiers.control_key() && !self.modifiers.alt_key() =>
                        {
                            if let Some(dialog) = self.nexus_dialog.as_mut() {
                                dialog.input.push_str(text);
                                dialog.files.clear();
                                dialog.selected = 0;
                                dialog.scroll = 0;
                                dialog.message.clear();
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                if self.set_dialog.is_some() {
                    match &key {
                        Key::Named(NamedKey::Escape) => {
                            self.set_dialog = None;
                            self.status = "load body/set cancelled".to_owned();
                        }
                        Key::Named(NamedKey::Enter) => self.load_selected_set(state),
                        Key::Named(NamedKey::ArrowUp) => self.move_set_selection(state, -1),
                        Key::Named(NamedKey::ArrowDown) => self.move_set_selection(state, 1),
                        Key::Named(NamedKey::PageUp) => self.move_set_selection(state, -5),
                        Key::Named(NamedKey::PageDown) => self.move_set_selection(state, 5),
                        Key::Named(NamedKey::Backspace) => {
                            if let Some(dialog) = self.set_dialog.as_mut() {
                                dialog.filter.pop();
                                refresh_set_filter(dialog);
                                dialog.message.clear();
                            }
                        }
                        Key::Character(text)
                            if !self.modifiers.control_key() && !self.modifiers.alt_key() =>
                        {
                            if let Some(dialog) = self.set_dialog.as_mut() {
                                dialog.filter.push_str(text);
                                refresh_set_filter(dialog);
                                dialog.message.clear();
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                if self.preset_dialog.is_some() {
                    match &key {
                        Key::Named(NamedKey::Escape) => {
                            self.preset_dialog = None;
                            self.status = "load preset cancelled".to_owned();
                        }
                        Key::Named(NamedKey::Enter) => self.load_selected_preset(state),
                        Key::Named(NamedKey::ArrowUp) => self.move_preset_selection(state, false),
                        Key::Named(NamedKey::ArrowDown) => self.move_preset_selection(state, true),
                        Key::Named(NamedKey::Backspace) => {
                            if let Some(dialog) = self.preset_dialog.as_mut() {
                                dialog.filter.pop();
                                refresh_preset_filter(dialog, &self.presets);
                                dialog.message.clear();
                            }
                        }
                        Key::Character(text)
                            if !self.modifiers.control_key() && !self.modifiers.alt_key() =>
                        {
                            if let Some(dialog) = self.preset_dialog.as_mut() {
                                dialog.filter.push_str(text);
                                refresh_preset_filter(dialog, &self.presets);
                                dialog.message.clear();
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                if self.import_dialog.is_some() {
                    match &key {
                        Key::Named(NamedKey::Escape) => {
                            self.import_dialog = None;
                            self.status = "import cancelled".to_owned();
                        }
                        Key::Named(NamedKey::Enter) => self.import_selected_from_dialog(state),
                        Key::Named(NamedKey::ArrowUp) => self.move_import_selection(state, false),
                        Key::Named(NamedKey::ArrowDown) => self.move_import_selection(state, true),
                        Key::Named(NamedKey::Backspace) => {
                            if let Some(dialog) = self.import_dialog.as_mut() {
                                dialog.filter.pop();
                                refresh_import_filter(dialog);
                                dialog.message.clear();
                            }
                        }
                        Key::Character(text)
                            if !self.modifiers.control_key() && !self.modifiers.alt_key() =>
                        {
                            if let Some(dialog) = self.import_dialog.as_mut() {
                                dialog.filter.push_str(text);
                                refresh_import_filter(dialog);
                                dialog.message.clear();
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                if self.fomod_dialog.is_some() {
                    match &key {
                        Key::Named(NamedKey::Escape) => {
                            self.fomod_dialog = None;
                            self.mods_status = "FOMOD configure cancelled".to_owned();
                        }
                        Key::Named(NamedKey::Enter) => self.apply_fomod_dialog(),
                        Key::Named(NamedKey::ArrowUp) => self.move_fomod_cursor(state, false),
                        Key::Named(NamedKey::ArrowDown) => self.move_fomod_cursor(state, true),
                        Key::Named(NamedKey::Space) => self.toggle_fomod_cursor(),
                        Key::Character(text) if text == " " => self.toggle_fomod_cursor(),
                        _ => {}
                    }
                    return;
                }
                if self.collections_open {
                    if self.collection_tools_dialog.is_some() {
                        let busy = self
                            .collection_tools_dialog
                            .as_ref()
                            .is_some_and(|dialog| dialog.busy);
                        let confirm = self
                            .collection_tools_dialog
                            .as_ref()
                            .is_some_and(|dialog| dialog.confirm);
                        match &key {
                            Key::Named(NamedKey::Escape) => {
                                if confirm {
                                    if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                                        dialog.confirm = false;
                                        dialog.message = "run cancelled".to_owned();
                                    }
                                } else if busy {
                                    if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                                        dialog.message =
                                            "tool is still running; wait for it to finish"
                                                .to_owned();
                                    }
                                } else {
                                    self.collection_tools_dialog = None;
                                }
                            }
                            Key::Named(NamedKey::Enter) if !busy => {
                                self.run_selected_collection_tool();
                            }
                            Key::Named(NamedKey::ArrowUp) if !busy => {
                                if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                                    dialog.selected = dialog.selected.saturating_sub(1);
                                    dialog.confirm = false;
                                    dialog.message =
                                        format!("selected '{}'", dialog.tools[dialog.selected].name);
                                }
                            }
                            Key::Named(NamedKey::ArrowDown) if !busy => {
                                if let Some(dialog) = self.collection_tools_dialog.as_mut() {
                                    dialog.selected = (dialog.selected + 1)
                                        .min(dialog.tools.len().saturating_sub(1));
                                    dialog.confirm = false;
                                    dialog.message =
                                        format!("selected '{}'", dialog.tools[dialog.selected].name);
                                }
                            }
                            _ => {}
                        }
                        return;
                    }
                    if let Some(path) = self.collections_delete_confirm.clone() {
                        if matches!(&key, Key::Named(NamedKey::Escape)) || key_is(&key, "n") {
                            self.collections_delete_confirm = None;
                            self.collections_message = "delete cancelled".to_owned();
                        } else if matches!(&key, Key::Named(NamedKey::Enter))
                            || key_is(&key, "y")
                        {
                            self.collections_delete_confirm = None;
                            if self.collections_busy {
                                self.collections_message =
                                    "cannot delete while collection install is running".to_owned();
                            } else {
                                self.delete_download_confirmed(&path);
                            }
                        }
                        return;
                    }
                    if self.modifiers.control_key() && key_is(&key, "v") {
                        self.collections_input_focus = true;
                        match read_clipboard_text() {
                            Ok(text) => {
                                let cleaned = text
                                    .trim()
                                    .lines()
                                    .next()
                                    .unwrap_or("")
                                    .trim()
                                    .to_owned();
                                if cleaned.is_empty() {
                                    self.collections_message =
                                        "clipboard contains no text".to_owned();
                                } else {
                                    self.collections_slug.push_str(&cleaned);
                                    self.collections_message.clear();
                                }
                            }
                            Err(error) => self.collections_message = error,
                        }
                        return;
                    }
                    if self.modifiers.control_key() && key_is(&key, "u") {
                        self.collections_slug.clear();
                        self.collections_message.clear();
                        return;
                    }
                    match &key {
                        Key::Named(NamedKey::Escape) => {
                            self.collections_open = false;
                            self.collections_delete_confirm = None;
                        }
                        Key::Named(NamedKey::Tab) => {
                            self.collections_optional = !self.collections_optional;
                        }
                        Key::Named(NamedKey::Enter) => self.start_collection_install(),
                        Key::Named(NamedKey::Backspace) => {
                            self.collections_slug.pop();
                            self.collections_message.clear();
                        }
                        Key::Named(NamedKey::ArrowUp) => {
                            let layout = collections_layout(state.width, state.height, self.collection_warning_lines().len());
                            let max_scroll = self
                                .collections_downloads
                                .len()
                                .saturating_sub(layout.max_rows);
                            self.collections_scroll =
                                self.collections_scroll.saturating_sub(1).min(max_scroll);
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            let layout = collections_layout(state.width, state.height, self.collection_warning_lines().len());
                            let max_scroll = self
                                .collections_downloads
                                .len()
                                .saturating_sub(layout.max_rows);
                            self.collections_scroll =
                                (self.collections_scroll + 1).min(max_scroll);
                        }
                        Key::Character(text)
                            if !self.modifiers.control_key() && !self.modifiers.alt_key() =>
                        {
                            self.collections_input_focus = true;
                            self.collections_slug.push_str(text);
                            self.collections_message.clear();
                        }
                        _ => {}
                    }
                    return;
                }
                if self.convert_dialog.is_some() {
                    let mut run_convert = false;
                    let mut cancel_convert = false;
                    let mut refresh_convert = false;
                    let profile_names: Vec<String> =
                        self.profiles.iter().map(|profile| profile.name.clone()).collect();
                    let candidates: Vec<String> = self
                        .convert_dialog
                        .as_ref()
                        .map(|dialog| {
                            self.discover_convert_target_sets(&dialog.target_dir)
                                .into_iter()
                                .map(|(_, name)| name)
                                .collect()
                        })
                        .unwrap_or_default();
                    if let Some(dialog) = self.convert_dialog.as_mut() {
                        match &key {
                            Key::Named(NamedKey::Escape) => cancel_convert = true,
                            Key::Named(NamedKey::ArrowUp) => {
                                dialog.selected = dialog.selected.saturating_sub(1);
                            }
                            Key::Named(NamedKey::ArrowDown) => {
                                let previous = dialog.selected;
                                dialog.selected =
                                    (dialog.selected + 1).min(CONVERT_FIELD_COUNT - 1);
                                if previous == 0 {
                                    refresh_convert = true;
                                }
                            }
                            Key::Named(NamedKey::F5) => refresh_convert = true,
                            Key::Named(NamedKey::Enter) => match dialog.selected {
                                0 => {
                                    refresh_convert = true;
                                    dialog.selected = 1;
                                }
                                1 => refresh_convert = true,
                                2 => dialog.mode = (dialog.mode + 1) % 2,
                                3..=5 => dialog.selected += 1,
                                6 => dialog.bundle_textures = !dialog.bundle_textures,
                                7 => run_convert = true,
                                8 => cancel_convert = true,
                                _ => {}
                            },
                            Key::Named(NamedKey::ArrowLeft)
                            | Key::Named(NamedKey::ArrowRight) => {
                                let left = matches!(&key, Key::Named(NamedKey::ArrowLeft));
                                match dialog.selected {
                                    1 => {
                                        if candidates.is_empty() {
                                            refresh_convert = true;
                                        } else {
                                            let delta = if left { -1i32 } else { 1 };
                                            let current = candidates.iter().position(|name| {
                                                name.eq_ignore_ascii_case(&dialog.target_set)
                                            });
                                            let next = match current {
                                                Some(index) => ((index as i32 + delta)
                                                    .rem_euclid(candidates.len() as i32))
                                                    as usize,
                                                None => {
                                                    if left {
                                                        candidates.len() - 1
                                                    } else {
                                                        0
                                                    }
                                                }
                                            };
                                            dialog.target_set = candidates[next].clone();
                                            refresh_convert = true;
                                        }
                                    }
                                    2 => dialog.mode = (dialog.mode + 1) % 2,
                                    5 => {
                                        dialog.profile = cycle_dialog_profile(
                                            &dialog.profile,
                                            &profile_names,
                                            if left { -1 } else { 1 },
                                        );
                                    }
                                    6 => dialog.bundle_textures = !dialog.bundle_textures,
                                    _ => {}
                                }
                            }
                            Key::Named(NamedKey::Backspace) => match dialog.selected {
                                0 => {
                                    dialog.target_dir.pop();
                                }
                                3 => {
                                    dialog.mod_name.pop();
                                }
                                4 => {
                                    dialog.out_nif.pop();
                                }
                                5 => {
                                    dialog.profile.pop();
                                }
                                _ => {}
                            },
                            Key::Character(text)
                                if !self.modifiers.control_key()
                                    && !self.modifiers.alt_key() =>
                            {
                                match dialog.selected {
                                    0 => dialog.target_dir.push_str(text),
                                    3 => dialog.mod_name.push_str(text),
                                    4 => dialog.out_nif.push_str(text),
                                    5 => dialog.profile.push_str(text),
                                    6 if text == " " => {
                                        dialog.bundle_textures = !dialog.bundle_textures;
                                    }
                                    _ => {}
                                }
                            }
                            _ => {}
                        }
                    }
                    if refresh_convert {
                        self.refresh_convert_dialog_preview();
                    }
                    if cancel_convert {
                        self.convert_dialog = None;
                        self.status = "convert cancelled".to_owned();
                    } else if run_convert {
                        self.execute_convert_dialog(state);
                    }
                    return;
                }
                if self.batch_dialog.is_some() {
                    if self
                        .batch_dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.busy)
                    {
                        return;
                    }
                    let mut run_build = false;
                    let mut cancel_build = false;
                    let profile_names: Vec<String> =
                        self.profiles.iter().map(|profile| profile.name.clone()).collect();
                    if let Some(dialog) = &mut self.batch_dialog {
                        match &key {
                            Key::Named(NamedKey::Escape) => cancel_build = true,
                            Key::Named(NamedKey::ArrowUp) => {
                                dialog.selected = dialog.selected.saturating_sub(1);
                            }
                            Key::Named(NamedKey::ArrowDown) => {
                                dialog.selected =
                                    (dialog.selected + 1).min(BATCH_FIELD_COUNT - 1);
                            }
                            Key::Named(NamedKey::Enter) => match dialog.selected {
                                0..=4 => dialog.selected += 1,
                                5 => dialog.first_person_raw = !dialog.first_person_raw,
                                6 => dialog.selected += 1,
                                7 => dialog.conflict = (dialog.conflict + 1) % 4,
                                8 => run_build = true,
                                9 => cancel_build = true,
                                _ => {}
                            },
                            Key::Named(NamedKey::ArrowLeft) if dialog.selected == 5 => {
                                dialog.first_person_raw = !dialog.first_person_raw;
                            }
                            Key::Named(NamedKey::ArrowRight) if dialog.selected == 5 => {
                                dialog.first_person_raw = !dialog.first_person_raw;
                            }
                            Key::Named(NamedKey::ArrowLeft) if dialog.selected == 6 => {
                                dialog.profile =
                                    cycle_dialog_profile(&dialog.profile, &profile_names, -1);
                            }
                            Key::Named(NamedKey::ArrowRight) if dialog.selected == 6 => {
                                dialog.profile =
                                    cycle_dialog_profile(&dialog.profile, &profile_names, 1);
                            }
                            Key::Named(NamedKey::ArrowLeft) if dialog.selected == 7 => {
                                dialog.conflict = (dialog.conflict + 3) % 4;
                            }
                            Key::Named(NamedKey::ArrowRight) if dialog.selected == 7 => {
                                dialog.conflict = (dialog.conflict + 1) % 4;
                            }
                            Key::Named(NamedKey::Backspace) => match dialog.selected {
                                0 => {
                                    dialog.preset.pop();
                                }
                                1 => {
                                    dialog.filter.pop();
                                }
                                2 => {
                                    dialog.mod_name.pop();
                                }
                                3 => {
                                    dialog.output_dir.pop();
                                }
                                4 => {
                                    dialog.first_person_nif.pop();
                                }
                                6 => {
                                    dialog.profile.pop();
                                }
                                _ => {}
                            },
                            Key::Character(text)
                                if !self.modifiers.control_key() && !self.modifiers.alt_key() =>
                            {
                                match dialog.selected {
                                    0 => dialog.preset.push_str(text),
                                    1 => dialog.filter.push_str(text),
                                    2 => dialog.mod_name.push_str(text),
                                    3 => dialog.output_dir.push_str(text),
                                    4 => dialog.first_person_nif.push_str(text),
                                    5 if text == " " => {
                                        dialog.first_person_raw = !dialog.first_person_raw;
                                    }
                                    6 => dialog.profile.push_str(text),
                                    7 if text == " " => {
                                        dialog.conflict = (dialog.conflict + 1) % 4;
                                    }
                                    _ => {}
                                }
                            }
                            _ => {}
                        }
                    }
                    if cancel_build {
                        self.batch_dialog = None;
                        self.status = "batch build cancelled".to_owned();
                    } else if run_build {
                        self.execute_batch_dialog();
                    }
                    return;
                }
                if self.build_dialog.is_some() {
                    let mut run_build = false;
                    let mut cancel_build = false;
                    let profile_names: Vec<String> =
                        self.profiles.iter().map(|profile| profile.name.clone()).collect();
                    if let Some(dialog) = &mut self.build_dialog {
                        match &key {
                            Key::Named(NamedKey::Escape) => cancel_build = true,
                            Key::Named(NamedKey::ArrowUp) => {
                                dialog.selected = dialog.selected.saturating_sub(1);
                            }
                            Key::Named(NamedKey::ArrowDown) => {
                                dialog.selected = (dialog.selected + 1).min(BUILD_FIELD_COUNT - 1);
                            }
                            Key::Named(NamedKey::ArrowLeft) if dialog.selected == 3 => {
                                dialog.profile =
                                    cycle_dialog_profile(&dialog.profile, &profile_names, -1);
                            }
                            Key::Named(NamedKey::ArrowRight) if dialog.selected == 3 => {
                                dialog.profile =
                                    cycle_dialog_profile(&dialog.profile, &profile_names, 1);
                            }
                            Key::Named(NamedKey::Enter) => match dialog.selected {
                                0..=3 => dialog.selected += 1,
                                4 => dialog.bundle_textures = !dialog.bundle_textures,
                                5 => run_build = true,
                                6 => cancel_build = true,
                                _ => {}
                            },
                            Key::Named(NamedKey::Backspace) => match dialog.selected {
                                0 => {
                                    dialog.mod_name.pop();
                                }
                                1 => {
                                    dialog.craft_name.pop();
                                }
                                2 => {
                                    dialog.first_person.pop();
                                }
                                3 => {
                                    dialog.profile.pop();
                                }
                                _ => {}
                            },
                            Key::Character(text)
                                if !self.modifiers.control_key() && !self.modifiers.alt_key() =>
                            {
                                match dialog.selected {
                                    0 => dialog.mod_name.push_str(text),
                                    1 => dialog.craft_name.push_str(text),
                                    2 => dialog.first_person.push_str(text),
                                    3 => dialog.profile.push_str(text),
                                    4 if text == " " => {
                                        dialog.bundle_textures = !dialog.bundle_textures;
                                    }
                                    _ => {}
                                }
                            }
                            _ => {}
                        }
                    }
                    if cancel_build {
                        self.build_dialog = None;
                        self.status = "build cancelled".to_owned();
                    } else if run_build {
                        self.execute_build_dialog();
                    }
                    return;
                }
                if self.controls_open {
                    match &key {
                        Key::Named(NamedKey::Escape) | Key::Named(NamedKey::F1) => {
                            self.controls_open = false;
                        }
                        Key::Named(NamedKey::ArrowUp) => {
                            self.controls_scroll = self.controls_scroll.saturating_sub(1);
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            self.controls_scroll = self.controls_scroll.saturating_add(1);
                        }
                        Key::Named(NamedKey::PageUp) => {
                            self.controls_scroll = self.controls_scroll.saturating_sub(8);
                        }
                        Key::Named(NamedKey::PageDown) => {
                            self.controls_scroll = self.controls_scroll.saturating_add(8);
                        }
                        _ => {}
                    }
                    return;
                }
                if self.settings_open {
                    if let Some(index) = self.capturing_binding {
                        match &key {
                            Key::Named(NamedKey::Escape) => {
                                self.capturing_binding = None;
                            }
                            Key::Character(text)
                                if !self.modifiers.control_key() && !self.modifiers.alt_key() =>
                            {
                                let value = text.to_ascii_lowercase();
                                if !value.is_empty() && value != "q" {
                                    self.settings.set_binding(index, value);
                                    self.capturing_binding = None;
                                    self.save_settings();
                                }
                            }
                            _ => {}
                        }
                        return;
                    }
                    match &key {
                        Key::Named(NamedKey::Escape) => {
                            self.settings_open = false;
                            self.save_settings();
                        }
                        Key::Named(NamedKey::ArrowUp) => {
                            self.settings_selected = self.settings_selected.saturating_sub(1);
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            self.settings_selected = (self.settings_selected + 1)
                                .min(Settings::row_count() - 1);
                        }
                        Key::Named(NamedKey::Enter) => {
                            if self.settings_selected < ACTION_COUNT {
                                self.capturing_binding = Some(self.settings_selected);
                            } else if self.settings_selected == ACTION_COUNT + 5 {
                                self.settings.confirm_on_quit = !self.settings.confirm_on_quit;
                                self.save_settings();
                            } else if self.settings_selected == ACTION_COUNT + 7 {
                                self.settings.mods_group_by_category = !self.settings.mods_group_by_category;
                                self.save_settings();
                            } else if self.settings_selected == ACTION_COUNT + 6 {
                                self.settings_open = false;
                                self.prompt = Some(Prompt {
                                    title: "Nexus API key".to_owned(),
                                    hint: "Type/paste key: Enter saves & validates; empty Enter removes key; Esc cancels".to_owned(),
                                    value: String::new(),
                                    action: PromptAction::SetNexusKey,
                                    secret: true,
                                });
                            } else if self.settings_selected == ACTION_COUNT + 8 {
                                self.settings_open = false;
                                self.prompt = Some(Prompt {
                                    title: "Fallout 4 install path".to_owned(),
                                    hint: "Install dir or Data dir; Enter saves, empty Enter = auto-detect, Esc cancels".to_owned(),
                                    value: self.game_paths.fo4_game_path.clone().unwrap_or_default(),
                                    action: PromptAction::SetFo4GamePath,
                                    secret: false,
                                });
                            } else if self.settings_selected == ACTION_COUNT + 9 {
                                self.settings_open = false;
                                self.prompt = Some(Prompt {
                                    title: "Fallout 4 Proton/Wine prefix path".to_owned(),
                                    hint: "Prefix dir containing drive_c (for Plugins.txt/INI); Enter saves, empty = auto, Esc cancels".to_owned(),
                                    value: self.game_paths.fo4_prefix_path.clone().unwrap_or_default(),
                                    action: PromptAction::SetFo4PrefixPath,
                                    secret: false,
                                });
                            } else if self.settings_selected == ACTION_COUNT + 10 {
                                self.settings_open = false;
                                self.prompt = Some(Prompt {
                                    title: "Fallout 4 launch command (optional)".to_owned(),
                                    hint: "Command via sh -c when Play is pressed; empty = Steam default; Esc cancels".to_owned(),
                                    value: self.game_paths.fo4_launch_command.clone().unwrap_or_default(),
                                    action: PromptAction::SetFo4LaunchCommand,
                                    secret: false,
                                });
                            } else if self.settings_selected == ACTION_COUNT + 11 {
                                self.save_settings();
                                self.settings_open = false;
                                self.open_games_dialog();
                            } else if self.settings_selected == ACTION_COUNT + 12 {
                                self.settings.loot_sort = !self.settings.loot_sort;
                                self.save_settings();
                            }
                        }
                        Key::Named(NamedKey::ArrowLeft) => {
                            let index = self.settings_selected;
                            if index >= ACTION_COUNT {
                                self.settings.adjust_numeric(index, -1.0);
                                self.save_settings();
                            }
                        }
                        Key::Named(NamedKey::ArrowRight) => {
                            let index = self.settings_selected;
                            if index >= ACTION_COUNT {
                                self.settings.adjust_numeric(index, 1.0);
                                self.save_settings();
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                if self.workspace == Workspace::Mods && self.mod_search_active {
                    match &key {
                        Key::Named(NamedKey::Escape) => {
                            self.mod_search.clear();
                            self.mod_search_active = false;
                            self.mod_scroll = 0;
                            self.mods_status = "search cleared".to_owned();
                        }
                        Key::Named(NamedKey::Enter) => self.jump_to_first_search_match(state),
                        Key::Named(NamedKey::Backspace) => {
                            self.mod_search.pop();
                            self.mod_scroll = 0;
                            self.update_mod_search_status();
                        }
                        Key::Named(NamedKey::Space) => {
                            self.mod_search.push(' ');
                            self.mod_scroll = 0;
                            self.update_mod_search_status();
                        }
                        Key::Character(text)
                            if !self.modifiers.control_key() && !self.modifiers.alt_key() =>
                        {
                            self.mod_search.push_str(text);
                            self.mod_scroll = 0;
                            self.update_mod_search_status();
                        }
                        _ => {}
                    }
                    return;
                }
                let plain_keys = !self.modifiers.control_key() && !self.modifiers.alt_key();
                if self.modifiers.control_key() {
                    let lower = match &key {
                        Key::Character(text) => text.to_ascii_lowercase(),
                        _ => String::new(),
                    };
                    match lower.as_str() {
                        "f" if self.workspace == Workspace::Mods => {
                            self.mod_search_active = true;
                            self.update_mod_search_status();
                            return;
                        }
                        "n" => {
                            self.workspace = Workspace::Studio;
                            self.new_empty_outfit(state);
                            return;
                        }
                        "i" => {
                            self.open_clothing_import_dialog();
                            return;
                        }
                        "o" => {
                            self.open_prompt(MenuAction::Open);
                            return;
                        }
                        "s" => {
                            if self.modifiers.shift_key() {
                                self.open_prompt(MenuAction::SaveProjectAs);
                            } else {
                                self.save_project();
                            }
                            return;
                        }
                        "b" => {
                            if self.modifiers.shift_key() {
                                self.open_batch_dialog();
                            } else {
                                self.open_build_dialog();
                            }
                            return;
                        }
                        "c" if self.modifiers.shift_key() => {
                            self.open_convert_dialog();
                            return;
                        }
                        "+" | "=" if self.workspace == Workspace::Mods => {
                            self.settings.mods_font_px =
                                (self.settings.mods_font_px + 1.0).clamp(7.0, 24.0);
                            self.save_settings();
                            self.mods_status =
                                format!("mods font size: {:.0}px", self.settings.mods_font_px);
                            return;
                        }
                        "-" | "_" if self.workspace == Workspace::Mods => {
                            self.settings.mods_font_px =
                                (self.settings.mods_font_px - 1.0).clamp(7.0, 24.0);
                            self.save_settings();
                            self.mods_status =
                                format!("mods font size: {:.0}px", self.settings.mods_font_px);
                            return;
                        }
                        "0" if self.workspace == Workspace::Mods => {
                            self.settings.mods_font_px = 14.0;
                            self.save_settings();
                            self.mods_status = "mods font size: 14px (default)".to_owned();
                            return;
                        }
                        "m" => {
                            self.open_material_swap_dialog();
                            return;
                        }
                        "l" => {
                            self.open_preset_dialog();
                            return;
                        }
                        "e" => {
                            self.open_prompt(MenuAction::ExportNif);
                            return;
                        }
                        "q" => {
                            self.request_quit();
                            return;
                        }
                        _ => {}
                    }
                }
                if self.workspace == Workspace::Mods {
                    if self.collections_busy
                        && !matches!(&key, Key::Named(NamedKey::F1) | Key::Named(NamedKey::Tab))
                    {
                        self.mods_status =
                            "collection install is running in the background; wait before changing mods"
                                .to_owned();
                        return;
                    }
                    if let Some(confirm) = self.mods_confirm.clone() {
                        if matches!(&key, Key::Named(NamedKey::Escape)) || key_is(&key, "n") {
                            self.mods_confirm = None;
                            self.mods_status = "action cancelled".to_owned();
                        } else if matches!(&key, Key::Named(NamedKey::Enter)) || key_is(&key, "y") {
                            self.mods_confirm = None;
                            match confirm {
                                ModsConfirm::Purge => self.purge_profile(),
                                ModsConfirm::RemoveMod(mod_id) => self.remove_mod_confirmed(&mod_id),
                                ModsConfirm::DeleteProfile(name) => self.delete_profile_confirmed(&name),
                                ModsConfirm::ExportProfileOverwrite(path) => {
                                    self.export_profile_to(&path, true);
                                }
                                ModsConfirm::ImportProfileOverwrite(path) => {
                                    self.import_profile_from(&path, true);
                                }
                                ModsConfirm::ImportMo2Overwrite { instance, profile } => {
                                    self.import_mo2_from(&instance, profile.as_deref(), true);
                                }
                                ModsConfirm::ImportVortexOverwrite { state, profile } => {
                                    self.import_vortex_from(&state, profile.as_deref(), true);
                                }
                            }
                        }
                        return;
                    }
                    match &key {
                        Key::Named(NamedKey::Escape) => {
                            if self.mod_drag.is_some() {
                                self.mod_drag = None;
                                self.mods_status = "mod drag cancelled".to_owned();
                            } else if !self.mod_search.is_empty() {
                                self.mod_search.clear();
                                self.mod_search_active = false;
                                self.mod_scroll = 0;
                                self.mods_status = "search cleared".to_owned();
                            } else if self.profile_context.is_some() || self.mod_context.is_some() {
                                self.profile_context = None;
                                self.mod_context = None;
                            } else {
                                self.request_quit();
                            }
                        }
                        Key::Named(NamedKey::F5) => self.refresh_mods(),
                        Key::Named(NamedKey::F1) => {
                            if self.studio_tools_available() {
                                self.workspace = Workspace::Studio;
                            }
                            self.controls_open = true;
                            self.controls_scroll = 0;
                        }
                        Key::Named(NamedKey::Tab) if self.studio_tools_available() => {
                            self.workspace = Workspace::Studio;
                        }
                        Key::Character(ch) if ch.eq_ignore_ascii_case("q") => self.request_quit(),
                        _ => {}
                    }
                    return;
                }
                match &key {
                    Key::Named(NamedKey::F1) => {
                        self.controls_open = true;
                        self.controls_scroll = 0;
                        self.menu_open = false;
                        return;
                    }
                    Key::Named(NamedKey::Escape) => {
                        if self.menu_open {
                            self.menu_open = false;
                        } else {
                            self.request_quit();
                        }
                        return;
                    }
                    Key::Character(_) if plain_keys && ch_is_quit(&key) => {
                        self.request_quit();
                        return;
                    }
                    Key::Character(_) if plain_keys && key_is(&key, &self.settings.camera_reset) => {
                        self.yaw = DEFAULT_YAW;
                        self.pitch = DEFAULT_PITCH;
                        self.pan_x = 0.0;
                        self.pan_y = 0.0;
                        self.zoom = 1.0;
                        return;
                    }
                    Key::Character(_)
                        if plain_keys
                            && self.workspace == Workspace::Studio
                            && key_is(&key, "l") =>
                    {
                        self.open_preset_dialog();
                        return;
                    }
                    Key::Character(_) if plain_keys && key_is(&key, &self.settings.toggle_body) => {
                        self.toggle_mannequin_layer();
                        let st = &mut *state;
                        self.apply_values_from_session(st);
                        return;
                    }
                    Key::Character(_) if plain_keys && key_is(&key, &self.settings.toggle_variant) => {
                        if self.session.set().gen_weights {
                            self.small_mode = !self.small_mode;
                            self.status = if self.small_mode {
                                "showing small weights (_0)".to_owned()
                            } else {
                                "showing big weights (_1)".to_owned()
                            };
                            let st = &mut *state;
                            self.apply_values_from_session(st);
                        } else {
                            self.status = "set has no GenWeights variants".to_owned();
                        }
                        return;
                    }
                    Key::Character(_) if key_is(&key, &self.settings.undo) => {
                        if self.mode == Mode::Edit {
                            self.edit_undo_action(state);
                            return;
                        }
                        if let Some(previous) = self.history.pop() {
                            let current = self.session.values_snapshot();
                            self.redo.push(current);
                            let (big, small) = previous;
                            self.session.restore_values(&big, &small);
                            let st = &mut *state;
                            self.apply_values_from_session(st);
                        }
                        return;
                    }
                    Key::Character(_) if key_is(&key, &self.settings.redo) => {
                        if self.mode == Mode::Edit {
                            self.edit_redo_action(state);
                            return;
                        }
                        if let Some(next) = self.redo.pop() {
                            let current = self.session.values_snapshot();
                            self.history.push(current);
                            let (big, small) = next;
                            self.session.restore_values(&big, &small);
                            let st = &mut *state;
                            self.apply_values_from_session(st);
                        }
                        return;
                    }
                    Key::Named(NamedKey::Tab) => {
                        let next = match self.mode {
                            Mode::Sliders => Mode::Edit,
                            Mode::Edit => Mode::Weights,
                            Mode::Weights => Mode::Sliders,
                        };
                        self.switch_mode(next);
                        let st = &*state;
                        self.update_scroll(st);
                        let st = &mut *state;
                        self.refresh_meshes(st);
                        self.apply_values_from_session(st);
                        return;
                    }
                    _ => {}
                }
                if self.mode == Mode::Weights {
                    let bone_count = self
                        .editor
                        .as_ref()
                        .map(|e| e.bones().len())
                        .unwrap_or(0);
                    match key {
                        Key::Named(NamedKey::ArrowUp) => {
                            if self.paint_bone > 0 {
                                self.paint_bone -= 1;
                            }
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            if self.paint_bone + 1 < bone_count {
                                self.paint_bone += 1;
                            }
                        }
                        Key::Named(NamedKey::PageUp) => {
                            self.paint_bone = self.paint_bone.saturating_sub(5);
                        }
                        Key::Named(NamedKey::PageDown) => {
                            self.paint_bone = (self.paint_bone + 5).min(bone_count.saturating_sub(1));
                        }
                        Key::Named(NamedKey::ArrowLeft) => {
                            self.brush_strength = (self.brush_strength - 0.05).clamp(0.05, 1.0);
                        }
                        Key::Named(NamedKey::ArrowRight) => {
                            self.brush_strength = (self.brush_strength + 0.05).clamp(0.05, 1.0);
                        }
                        Key::Character(ref ch) if ch == "[" => {
                            self.brush_radius = (self.brush_radius - 5.0).clamp(5.0, 200.0);
                        }
                        Key::Character(ref ch) if ch == "]" => {
                            self.brush_radius = (self.brush_radius + 5.0).clamp(5.0, 200.0);
                        }
                        Key::Character(ref ch) if ch.eq_ignore_ascii_case("m") => {
                            self.paint_mode = match self.paint_mode.as_str() {
                                "add" => "subtract".to_owned(),
                                "subtract" => "set".to_owned(),
                                _ => "add".to_owned(),
                            };
                        }
                        Key::Character(ref ch) if ch.eq_ignore_ascii_case("s") => {
                            if let Some(editor) = &self.editor {
                                match editor.save(&self.weights_out) {
                                    Ok(report) => {
                                        self.status = format!(
                                            "saved {} ({} weighted verts)",
                                            self.weights_out.display(),
                                            report.weighted_vertices_after
                                        );
                                    }
                                    Err(error) => self.status = format!("save failed: {error}"),
                                }
                            }
                        }
                        _ => {}
                    }
                } else if self.mode == Mode::Edit {
                    let shapes: Vec<String> = self
                        .session
                        .set()
                        .shapes
                        .iter()
                        .map(|shape| shape.name.clone())
                        .collect();
                    let current_index = shapes
                        .iter()
                        .position(|name| name.eq_ignore_ascii_case(&self.edit_shape))
                        .unwrap_or(0);
                    match key {
                        Key::Named(NamedKey::ArrowUp) => {
                            if current_index > 0 {
                                let name = shapes[current_index - 1].clone();
                                self.set_edit_shape(&name);
                            }
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            if current_index + 1 < shapes.len() {
                                let name = shapes[current_index + 1].clone();
                                self.set_edit_shape(&name);
                            }
                        }
                        Key::Character(_) if plain_keys && key_is(&key, &self.settings.tool_select) => {
                            self.edit_tool = EditTool::Select;
                            self.status = "tool SELECT (drag a box)".to_owned();
                        }
                        Key::Character(_) if plain_keys && key_is(&key, &self.settings.tool_move) => {
                            self.edit_tool = EditTool::Move;
                            self.status = "tool MOVE (drag selected vertices)".to_owned();
                        }
                        Key::Character(_) if plain_keys && key_is(&key, &self.settings.tool_inflate) => {
                            self.edit_tool = EditTool::Inflate;
                            self.status = "tool INFLATE (drag up/right; +/- one-pixel nudge)".to_owned();
                        }
                        Key::Character(_) if plain_keys && key_is(&key, &self.settings.tool_deflate) => {
                            self.edit_tool = EditTool::Deflate;
                            self.status = "tool DEFLATE (drag up/right; +/- one-pixel nudge)".to_owned();
                        }
                        Key::Character(_) if plain_keys && key_is(&key, &self.settings.tool_smooth) => {
                            self.edit_tool = EditTool::Smooth;
                            self.status = "tool SMOOTH (click selected region)".to_owned();
                        }
                        Key::Character(ref ch) if plain_keys && ch == "6" => {
                            self.edit_tool = EditTool::Lasso;
                            self.status = "tool LASSO (drag loop; Shift add / Ctrl subtract)".to_owned();
                        }
                        Key::Character(ref ch) if plain_keys && ch == "7" => {
                            self.edit_tool = EditTool::Brush;
                            self.status = "tool BRUSH SELECT (drag; Shift/Ctrl subtract; [ ] radius)".to_owned();
                        }
                        Key::Character(ref ch) if plain_keys && ch == "8" => {
                            self.edit_tool = EditTool::Flatten;
                            self.status = "tool FLATTEN (click selection to flatten toward average plane)".to_owned();
                        }
                        Key::Character(ref ch) if plain_keys && ch == "9" => {
                            self.edit_tool = EditTool::Pinch;
                            self.status = "tool PINCH (click selection to tighten toward center)".to_owned();
                        }
                        Key::Character(ref ch) if plain_keys && ch == "[" => {
                            self.brush_radius = (self.brush_radius - 5.0).clamp(5.0, 200.0);
                            self.status = format!("brush radius {:.0}px", self.brush_radius);
                        }
                        Key::Character(ref ch) if plain_keys && ch == "]" => {
                            self.brush_radius = (self.brush_radius + 5.0).clamp(5.0, 200.0);
                            self.status = format!("brush radius {:.0}px", self.brush_radius);
                        }
                        Key::Character(_) if plain_keys && key_is(&key, &self.settings.nudge_plus) => {
                            let step = self.one_pixel_step(state);
                            self.nudge_selected(state, step);
                        }
                        Key::Character(_) if plain_keys && key_is(&key, &self.settings.nudge_minus) => {
                            let step = self.one_pixel_step(state);
                            self.nudge_selected(state, -step);
                        }
                        Key::Character(_) if plain_keys && key_is(&key, &self.settings.select_all) => {
                            let count = self.current_edit_mesh().map(|mesh| mesh.positions.len()).unwrap_or(0);
                            self.edit_selection = (0..count as u16).collect();
                            self.status = format!("selected all {count} vertices on {}", self.edit_shape);
                        }
                        Key::Character(_) if plain_keys && key_is(&key, &self.settings.clear_selection) => {
                            self.edit_selection.clear();
                            self.status = "selection cleared".to_owned();
                        }
                        Key::Named(NamedKey::Delete) | Key::Named(NamedKey::Backspace) => {
                            self.delete_selected_vertices(state);
                        }
                        _ => {}
                    }
                } else {
                    let count = self.session.slider_count();
                    match key {
                        Key::Named(NamedKey::ArrowUp) => {
                            if self.selected > 0 {
                                self.selected -= 1;
                            }
                        }
                        Key::Named(NamedKey::ArrowDown) => {
                            if self.selected + 1 < count {
                                self.selected += 1;
                            }
                        }
                        Key::Named(NamedKey::PageUp) => {
                            self.selected = self.selected.saturating_sub(5);
                        }
                        Key::Named(NamedKey::PageDown) => {
                            self.selected = (self.selected + 5).min(count.saturating_sub(1));
                        }
                        Key::Named(NamedKey::ArrowLeft) => {
                            self.push_history();
                            let value = (self.current_value(self.selected) - 1.0).clamp(0.0, 100.0);
                            self.set_current_value(self.selected, value);
                        }
                        Key::Named(NamedKey::ArrowRight) => {
                            self.push_history();
                            let value = (self.current_value(self.selected) + 1.0).clamp(0.0, 100.0);
                            self.set_current_value(self.selected, value);
                        }
                        Key::Character(_) if plain_keys && key_is(&key, &self.settings.save_preset) => {
                            let (big_values, small_values) = self.session.values_snapshot();
                            let set = self.session.set();
                            let mut values = Vec::new();
                            for (index, slider) in set.sliders.iter().enumerate() {
                                if let Some(value) = big_values.get(index) {
                                    values.push((slider.name.clone(), *value, "big".to_owned()));
                                }
                                if set.gen_weights
                                    && let Some(value) = small_values.get(index)
                                {
                                    values.push((slider.name.clone(), *value, "small".to_owned()));
                                }
                            }
                            let preset = slider::Preset {
                                name: self.args.preset_save_name.clone(),
                                set: set.name.clone(),
                                values,
                            };
                            let path = slider::preset_save_path(&self.args.dir, &preset.name);
                            match slider::write_presets_file(&path, std::slice::from_ref(&preset)) {
                                Ok(()) => {
                                    self.status = format!(
                                        "saved preset '{}' ({} values) to {}",
                                        preset.name,
                                        preset.values.len(),
                                        path.display()
                                    );
                                    self.presets = slider::load_presets(&self.args.dir);
                                }
                                Err(error) => {
                                    self.status = format!("preset save failed: {error}");
                                }
                            }
                        }
                        Key::Character(_) if plain_keys && key_is(&key, &self.settings.reset_sliders) => {
                            self.push_history();
                            self.session.reset_defaults();
                        }
                        Key::Character(_)
                            if plain_keys
                                && key_is(&key, &self.settings.next_preset)
                                && !self.presets.is_empty() =>
                        {
                            let next = match self.preset_index {
                                Some(i) => (i + 1) % self.presets.len(),
                                None => 0,
                            };
                            let preset_name = self.presets[next].name.clone();
                            let preset_set = self.presets[next].set.clone();
                            let preset_values = self.presets[next].values.len();
                            self.push_history();
                            self.preset_index = Some(next);
                            self.session.reset_defaults();
                            let gen_weights = self.session.set().gen_weights;
                            let names: Vec<String> = self
                                .session
                                .set()
                                .sliders
                                .iter()
                                .map(|s| s.name.clone())
                                .collect();
                            for (name, value, size) in &self.presets[next].values {
                                if !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                                    continue;
                                }
                                if size.eq_ignore_ascii_case("small") {
                                    if gen_weights {
                                        self.session.set_small_value_by_name(name, *value);
                                    }
                                } else {
                                    self.session.set_value_by_name(name, *value);
                                }
                            }
                            self.status = format!(
                                "preset {}/{}: '{}' [{}] ({} value(s))",
                                next + 1,
                                self.presets.len(),
                                preset_name,
                                preset_set,
                                preset_values
                            );
                        }
                        _ => {}
                    }
                }
                let st = &*state;
                self.update_scroll(st);
                let st = &mut *state;
                self.apply_values_from_session(st);
            }
            WindowEvent::RedrawRequested => {
                let state = &mut *state;
                self.update_scroll(state);
                self.render(state);
                if self.args.max_frames > 0 && state.rendered_frames >= self.args.max_frames {
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

}

fn merge_presets(target: &mut Vec<slider::Preset>, extra: &[slider::Preset]) {
    for preset in extra {
        if !target.iter().any(|existing| {
            existing.name.eq_ignore_ascii_case(&preset.name)
                && existing.set.eq_ignore_ascii_case(&preset.set)
        }) {
            target.push(preset.clone());
        }
    }
}

fn preset_slider_overlap(preset: &slider::Preset, set: &slider::SliderSet) -> usize {
    let names: BTreeSet<String> = set
        .sliders
        .iter()
        .map(|slider| slider.name.to_ascii_lowercase())
        .collect();
    let mut seen = BTreeSet::new();
    preset
        .values
        .iter()
        .filter(|(name, _, size)| {
            !size.eq_ignore_ascii_case("small") && seen.insert(name.to_ascii_lowercase())
        })
        .filter(|(name, _, _)| names.contains(&name.to_ascii_lowercase()))
        .count()
}

fn mannequin_preset_score(
    preset: &slider::Preset,
    set: &slider::SliderSet,
    overlap: usize,
) -> i32 {
    let mut score = overlap as i32 * 2;
    if preset.set.eq_ignore_ascii_case(&set.name) {
        score += 100;
    }
    let name = preset.name.to_ascii_lowercase();
    if name.contains("outfit") {
        score -= 100;
    }
    if name.contains("zeroed") {
        score -= 50;
    }
    if name.contains("vanilla") {
        score -= 30;
    }
    if name == "custompreset" {
        score += 80;
    }
    if name.contains("curvy") {
        score += 60;
    }
    if name.contains("chubby") || name.contains("slim") {
        score += 20;
    }
    if name.contains("default") {
        score += 10;
    }
    score
}

/// Pick the body/game preset used by the preview mannequin.
///
/// Order: explicit `--mannequin-preset` (`none`/empty = raw defaults), then an
/// outfit `--preset` that actually fits the body (its set matches the mannequin
/// set, or enough slider names overlap), then the best matching preset from the
/// body/game BodySlide presets (e.g. `CBBE Curvy`), else raw defaults. This
/// prevents a small/outfit-only test preset from warping the mannequin.
fn choose_mannequin_preset(
    mannequin_set: &slider::SliderSet,
    presets: &[slider::Preset],
    outfit_preset: Option<&str>,
    explicit: Option<&str>,
) -> Option<String> {
    if let Some(raw) = explicit {
        let name = raw.trim();
        if name.is_empty()
            || name.eq_ignore_ascii_case("none")
            || name.eq_ignore_ascii_case("defaults")
        {
            return None;
        }
        return presets
            .iter()
            .find(|preset| preset.name.eq_ignore_ascii_case(name))
            .map(|preset| preset.name.clone());
    }
    let compatible = |preset: &slider::Preset| -> bool {
        let overlap = preset_slider_overlap(preset, mannequin_set);
        overlap >= 5 || (preset.set.eq_ignore_ascii_case(&mannequin_set.name) && overlap > 0)
    };
    if let Some(outfit_name) = outfit_preset
        && let Some(preset) = presets
            .iter()
            .find(|preset| preset.name.eq_ignore_ascii_case(outfit_name))
        && compatible(preset)
    {
        return Some(preset.name.clone());
    }
    presets
        .iter()
        .filter(|preset| compatible(preset))
        .max_by_key(|preset| mannequin_preset_score(preset, mannequin_set, preset_slider_overlap(preset, mannequin_set)))
        .map(|preset| preset.name.clone())
}

fn apply_setup(
    session: &mut MorphSession,
    presets: &[slider::Preset],
    preset_name: Option<&str>,
    values: &[(String, f32)],
) {
    if let Some(preset_name) = preset_name
        && let Some(found) = presets
            .iter()
            .find(|preset| preset.name.eq_ignore_ascii_case(preset_name))
    {
        for (name, value, size) in &found.values {
            if size.eq_ignore_ascii_case("small") {
                if session.set().gen_weights {
                    session.set_small_value_by_name(name, *value);
                }
            } else {
                session.set_value_by_name(name, *value);
            }
        }
    }
    for (name, value) in values {
        session.set_value_by_name(name, *value);
    }
}

fn load_aux_texture(resolver: &AssetResolver, relative: &str) -> Option<TexturePixels> {
    match resolver.read(relative) {
        Ok(Some(bytes)) => match dds::decode_dds(&bytes) {
            Ok((width, height, rgba)) => Some(TexturePixels { width, height, rgba }),
            Err(error) => {
                eprintln!("texture '{relative}': {error}");
                None
            }
        },
        Ok(None) => None,
        Err(error) => {
            eprintln!("texture '{relative}': {error}");
            None
        }
    }
}

fn load_textures_from_nif(
    nif_path: &Path,
    resolver: &AssetResolver,
    textures: &mut Vec<LoadedTexture>,
    map: &mut HashMap<String, usize>,
) {
    let Ok(nif) = NifFile::open(nif_path) else {
        return;
    };
    let names = nif.shape_names().unwrap_or_default();
    for (index, shape_name) in names.iter().enumerate() {
        let paths = nif.shape_texture_paths(index as u32).unwrap_or_default();
        let lower = |path: &&String| path.to_ascii_lowercase();
        let diffuse = paths
            .iter()
            .find(|path| lower(path).ends_with("_d.dds"))
            .or_else(|| {
                paths.iter().find(|path| {
                    let low = lower(path);
                    !low.ends_with("_n.dds") && !low.ends_with("_s.dds")
                })
            })
            .or_else(|| paths.first());
        let Some(relative) = diffuse else {
            continue;
        };
        match resolver.read(relative) {
            Ok(Some(bytes)) => match dds::decode_dds(&bytes) {
                Ok((width, height, rgba)) => {
                    let has_alpha = texture_has_cutout_alpha(&rgba);
                    let normal = paths
                        .iter()
                        .find(|path| path.to_ascii_lowercase().ends_with("_n.dds"))
                        .and_then(|path| load_aux_texture(resolver, path));
                    let specular = paths
                        .iter()
                        .find(|path| path.to_ascii_lowercase().ends_with("_s.dds"))
                        .and_then(|path| load_aux_texture(resolver, path));
                    let texture_index = textures.len();
                    textures.push(LoadedTexture {
                        width,
                        height,
                        rgba,
                        has_alpha,
                        normal,
                        specular,
                    });
                    map.insert(shape_name.to_ascii_lowercase(), texture_index);
                }
                Err(error) => eprintln!("texture '{relative}': {error}"),
            },
            Ok(None) => eprintln!(
                "texture not found: '{relative}' (use --texture-dir <Data-map> or --texture-ba2 <archive.ba2>)"
            ),
            Err(error) => eprintln!("texture '{relative}': {error}"),
        }
    }
}

fn main() {
    let args = Args::parse();
    let dir = args.dir.clone();
    let sets = slider::load_slider_sets(&dir).expect("load slider sets");
    let set = sets
        .values()
        .find(|s| s.name.eq_ignore_ascii_case(&args.set))
        .unwrap_or_else(|| {
            eprintln!("slider set '{}' not found in {}", args.set, dir.display());
            std::process::exit(3);
        })
        .clone();
    let mut presets = slider::load_presets(&dir);
    if let Some(mannequin_dir) = args.mannequin_dir.as_deref()
        && mannequin_dir != dir
    {
        let extra = slider::load_presets(mannequin_dir);
        merge_presets(&mut presets, &extra);
    }
    for preset_file in &args.preset_files {
        let text = match std::fs::read_to_string(preset_file) {
            Ok(text) => text,
            Err(error) => {
                eprintln!("cannot read preset file {}: {error}", preset_file.display());
                std::process::exit(3);
            }
        };
        let extra = match slider::parse_presets(&text) {
            Ok(presets) => presets,
            Err(error) => {
                eprintln!("preset file {}: {error}", preset_file.display());
                std::process::exit(3);
            }
        };
        if extra.is_empty() {
            eprintln!(
                "preset file {} contains no <Preset> entries",
                preset_file.display()
            );
            std::process::exit(3);
        }
        merge_presets(&mut presets, &extra);
    }
    if let Some(preset_name) = &args.preset
        && !presets
            .iter()
            .any(|preset| preset.name.eq_ignore_ascii_case(preset_name))
    {
        eprintln!("preset '{preset_name}' not found");
        std::process::exit(3);
    }
    let mut values: Vec<(String, f32)> = Vec::new();
    for pair in &args.values {
        let Some((name, value)) = pair.split_once('=') else {
            eprintln!("invalid --value '{pair}' (expected Name=Percent)");
            std::process::exit(2);
        };
        let value: f32 = value.parse().unwrap_or_else(|_| {
            eprintln!("invalid slider value '{value}'");
            std::process::exit(2);
        });
        values.push((name.trim().to_owned(), value));
    }
    let start_mode = match args.start_mode.to_ascii_lowercase().as_str() {
        "sliders" => Mode::Sliders,
        "weights" => Mode::Weights,
        "edit" => Mode::Edit,
        other => {
            eprintln!("invalid --start-mode '{other}' (use sliders, weights or edit)");
            std::process::exit(2);
        }
    };
    let start_workspace = match args.start_workspace.to_ascii_lowercase().as_str() {
        "studio" => Workspace::Studio,
        "mods" => Workspace::Mods,
        "materials" => Workspace::Materials,
        "records" => Workspace::Records,
        other => {
            eprintln!("invalid --start-workspace '{other}' (use mods, studio, materials or records)");
            std::process::exit(2);
        }
    };
    let start_tool = match args.start_tool.to_ascii_lowercase().as_str() {
        "select" => EditTool::Select,
        "move" => EditTool::Move,
        "inflate" => EditTool::Inflate,
        "deflate" => EditTool::Deflate,
        "smooth" => EditTool::Smooth,
        "lasso" => EditTool::Lasso,
        "brush" | "brush-select" => EditTool::Brush,
        "flatten" => EditTool::Flatten,
        "pinch" => EditTool::Pinch,
        other => {
            eprintln!("invalid --start-tool '{other}' (use select, move, inflate, deflate, smooth, lasso, brush, flatten or pinch)");
            std::process::exit(2);
        }
    };
    let mut session = MorphSession::load(&dir, &set).expect("load source NIF/OSD");
    apply_setup(&mut session, &presets, args.preset.as_deref(), &values);
    if start_mode == Mode::Edit {
        session.set_zap_removal(false);
    }

    let mannequin = if let Some(mannequin_name) = args.mannequin_set.as_deref() {
        let mannequin_dir = args.mannequin_dir.clone().unwrap_or_else(|| dir.clone());
        let mannequin_sets =
            slider::load_slider_sets(&mannequin_dir).expect("load mannequin slider sets");
        let mannequin_set = mannequin_sets
            .values()
            .find(|candidate| candidate.name.eq_ignore_ascii_case(mannequin_name))
            .unwrap_or_else(|| {
                eprintln!(
                    "mannequin slider set '{}' not found in {}",
                    mannequin_name,
                    mannequin_dir.display()
                );
                std::process::exit(3);
            })
            .clone();
        if let Some(explicit) = args.mannequin_preset.as_deref() {
            let trimmed = explicit.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case("none")
                && !trimmed.eq_ignore_ascii_case("defaults")
                && !presets
                    .iter()
                    .any(|preset| preset.name.eq_ignore_ascii_case(trimmed))
            {
                eprintln!("mannequin preset '{trimmed}' not found");
                std::process::exit(3);
            }
        }
        let mannequin_preset = choose_mannequin_preset(
            &mannequin_set,
            &presets,
            args.preset.as_deref(),
            args.mannequin_preset.as_deref(),
        );
        let mut mannequin_session =
            MorphSession::load(&mannequin_dir, &mannequin_set).expect("load mannequin NIF/OSD");
        apply_setup(
            &mut mannequin_session,
            &presets,
            mannequin_preset.as_deref(),
            &values,
        );
        let (preset_big, preset_small) = mannequin_session.values_snapshot();
        eprintln!(
            "mannequin preset: {}",
            mannequin_preset.as_deref().unwrap_or("(body defaults)")
        );
        Some(Mannequin {
            session: mannequin_session,
            visible: !args.mannequin_hidden,
            preset_name: mannequin_preset,
            preset_big,
            preset_small,
        })
    } else {
        None
    };

    // Preview textures: search explicit dirs/BA2s plus ancestors of the
    // BodySlide dir (a mod's Textures/ folder often sits above Tools/BodySlide).
    let mut texture_search_dirs = args.texture_dirs.clone();
    let mut ancestor = dir.clone();
    for _ in 0..4 {
        texture_search_dirs.push(ancestor.clone());
        let Some(parent) = ancestor.parent() else {
            break;
        };
        ancestor = parent.to_path_buf();
    }
    let resolver = match AssetResolver::new(&texture_search_dirs, &args.texture_ba2s) {
        Ok(resolver) => Some(resolver),
        Err(error) => {
            eprintln!("texture resolver: {error}");
            None
        }
    };
    let mut textures: Vec<LoadedTexture> = Vec::new();
    let mut shape_textures: HashMap<String, usize> = HashMap::new();
    let mut mannequin_textures: HashMap<String, usize> = HashMap::new();
    if let Some(resolver) = &resolver {
        load_textures_from_nif(
            session.source_nif(),
            resolver,
            &mut textures,
            &mut shape_textures,
        );
        if let Some(mannequin) = &mannequin {
            load_textures_from_nif(
                mannequin.session.source_nif(),
                resolver,
                &mut textures,
                &mut mannequin_textures,
            );
        }
    }
    if textures.is_empty() {
        eprintln!(
            "preview textures: none loaded (use --texture-dir <Data-map> or --texture-ba2 <archive.ba2>)"
        );
    } else {
        eprintln!(
            "preview textures: {} loaded ({} outfit shape(s), {} mannequin shape(s))",
            textures.len(),
            shape_textures.len(),
            mannequin_textures.len()
        );
    }

    let paint_shape = args
        .paint_shape
        .clone()
        .or_else(|| set.shapes.first().map(|s| s.name.clone()))
        .unwrap_or_default();
    let editor = match WeightEditor::open(session.source_nif(), &paint_shape) {
        Ok(editor) => Some(editor),
        Err(error) => {
            eprintln!("weight painting unavailable: {error}");
            None
        }
    };
    let weights_out = args
        .weights_out
        .clone()
        .unwrap_or_else(|| PathBuf::from("studio_painted.nif"));
    let settings_path = args
        .settings
        .clone()
        .unwrap_or_else(default_settings_path);
    let settings = Settings::load(&settings_path);
    let nexus_key_set = nexus::read_api_key().is_ok();
    let nexus_usage = nexus::cached_nexus_usage();
    let dir_for_app = dir.clone();
    let start_alpha_cutout = args.alpha_cutout;
    let initial_preset_index = args.preset.as_deref().and_then(|name| {
        presets
            .iter()
            .position(|preset| preset.name.eq_ignore_ascii_case(name))
    });
    let event_loop = EventLoop::new().expect("create event loop");
    let mut app = App {
        args,
        session,
        startup_presets: presets.clone(),
        presets,
        preset_index: initial_preset_index,
        selected: 0,
        scroll: 0,
        yaw: DEFAULT_YAW,
        pitch: DEFAULT_PITCH,
        pan_x: 0.0,
        pan_y: 0.0,
        zoom: 1.0,
        cursor: PhysicalPosition::new(0.0, 0.0),
        dragging_slider: false,
        dragging_paint: false,
        dragging_mesh: false,
        dragging_pan: false,
        state: None,
        mode: start_mode,
        editor,
        paint_bone: 0,
        brush_radius: 40.0,
        brush_strength: 0.5,
        paint_mode: "add".to_owned(),
        weights_out,
        status: String::new(),
        font: FontAtlas::load_default(),
        small_mode: false,
        history: Vec::new(),
        redo: Vec::new(),
        textures,
        shape_textures,
        mannequin,
        mannequin_textures,
        edit_shape: paint_shape.clone(),
        edit_tool: start_tool,
        edit_selection: BTreeSet::new(),
        edit_undo: Vec::new(),
        edit_redo: Vec::new(),
        dragging_select: false,
        dragging_lasso: false,
        lasso_points: Vec::new(),
        dragging_brush_select: false,
        brush_select_subtract: false,
        selection_additive: false,
        selection_subtractive: false,
        dragging_edit: false,
        selection_box: None,
        edit_drag_offsets: BTreeMap::new(),
        edit_dirty: false,
        project_dir: dir_for_app,
        menu_open: false,
        prompt: None,
        modifiers: winit::keyboard::ModifiersState::empty(),
        quit_requested: false,
        settings,
        settings_path,
        settings_open: false,
        settings_selected: 0,
        capturing_binding: None,
        hidden_shapes: BTreeSet::new(),
        show_textures: true,
        alpha_cutout: start_alpha_cutout,
        layers_open: false,
        right_pressed: false,
        right_press_origin: (0.0, 0.0),
        right_dragged: false,
        confirm_quit_open: false,
        controls_open: false,
        controls_scroll: 0,
        build_dialog: None,
        batch_dialog: None,
        batch_progress: std::sync::Arc::new(Mutex::new(BatchUiProgress::default())),
        batch_result: std::sync::Arc::new(Mutex::new(None)),
        convert_dialog: None,
        material_dialog: None,
        material_preview_revision: 0,
        layout_dialog: None,
        workspace: start_workspace,
        profiles: Vec::new(),
        mods: Vec::new(),
        custom_categories: Vec::new(),
        selected_profile: 0,
        selected_mod: None,
        new_category_for_mod: None,
        rename_mod_for: None,
        mod_scroll: 0,
        mods_status: String::new(),
        mod_search: String::new(),
        mod_search_active: false,
        mods_tooltip_until: None,
        mods_tooltip_hovering: false,
        mods_loaded: false,
        mod_order_edges: Vec::new(),
        mods_confirm: None,
        mods_sidebar_pinned: true,
        mods_sidebar_peek: false,
        studio_sidebar_pinned: true,
        studio_sidebar_peek: false,
        nexus_key_set,
        nexus_usage,
        game_paths: modsmith_core::config::load_game_paths(),
        nexus_user: None,
        mod_context: None,
        mod_drag: None,
        profile_context: None,
        play_in_progress: None,
        play_result: std::sync::Arc::new(Mutex::new(None)),
        collections_open: false,
        collections_slug: String::new(),
        collections_input_focus: false,
        collections_optional: false,
        collections_state: None,
        collections_downloads: Vec::new(),
        collections_selected_download: None,
        collections_scroll: 0,
        collections_busy: false,
        collections_message: String::new(),
        collections_delete_confirm: None,
        collections_result: std::sync::Arc::new(Mutex::new(None)),
        collection_tools_dialog: None,
        collection_tool_hidden: false,
        collection_tool_result: std::sync::Arc::new(Mutex::new(None)),
        games_dialog: None,
        fomod_dialog: None,
        import_dialog: None,
        preset_dialog: None,
        set_dialog: None,
        nexus_dialog: None,
        nexus_busy: false,
        nexus_result: std::sync::Arc::new(Mutex::new(None)),
        mod_update_busy: false,
        mod_update_result: std::sync::Arc::new(Mutex::new(None)),
        records_index: None,
        records_busy: false,
        records_result: std::sync::Arc::new(Mutex::new(None)),
        records_progress: std::sync::Arc::new(Mutex::new(String::new())),
        records_error: None,
        records_status: String::new(),
        records_search: String::new(),
        records_search_active: false,
        records_filtered: Vec::new(),
        records_selected: 0,
        records_provider_selected: 0,
        records_scroll: 0,
        records_plugin_scroll: 0,
        records_plugin_filter: None,
        records_detail: None,
        records_detail_scroll: 0,
        records_browse: None,
        records_browse_filtered: Vec::new(),
        records_base: load_records_base_target(),
        records_batch_confirm: None,
        override_dialog: None,
    };
    if app.workspace == Workspace::Mods {
        app.refresh_mods();
    } else if app.workspace == Workspace::Materials {
        app.ensure_profiles_loaded();
        if app.enforce_workspace_for_profile() {
            app.refresh_mods();
        } else if app.material_dialog.is_none() {
            app.open_material_swap_dialog();
        }
    } else {
        app.ensure_profiles_loaded();
        if app.enforce_workspace_for_profile() {
            app.refresh_mods();
        } else if app.workspace == Workspace::Records {
            app.refresh_mods();
            app.start_records_index();
        }
    }
    if app.args.open_collections {
        app.open_collections_dialog();
    }
    if app.args.open_collection_tools {
        if !app.collections_open {
            app.open_collections_dialog();
        }
        app.open_collection_tools_dialog();
    }
    if app.args.open_games {
        app.open_games_dialog();
    }
    if let Some(mod_id) = app.args.open_fomod.clone() {
        app.open_fomod_dialog(&mod_id);
    }
    if let Err(error) = event_loop.run_app(&mut app) {
        eprintln!("event loop failed: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_tabs_are_hidden_for_non_fallout_profiles() {
        assert!(studio_available_for_profile_game(None));
        assert!(studio_available_for_profile_game(Some("fo4")));
        assert!(studio_available_for_profile_game(Some("FO4")));
        assert!(!studio_available_for_profile_game(Some("cp2077")));
        assert!(!studio_available_for_profile_game(Some("starfield")));
    }

    #[test]
    fn settings_roundtrip_and_key_matching() {
        let path = std::env::temp_dir().join(format!(
            "modsmith-studio-settings-test-{}.json",
            std::process::id()
        ));
        let mut settings = Settings::default();
        assert_eq!(settings.binding(0), "b");
        settings.set_binding(0, "m".to_owned());
        settings.rotate_speed = 0.012;
        settings.save(&path).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.binding(0), "m");
        assert!((loaded.rotate_speed - 0.012).abs() < 1e-6);
        assert_eq!(loaded.mods_font_px, 14.0);
        assert_eq!(loaded.last_profile, None);
        let mut collapse_test = Settings::default();
        collapse_test.collapsed_categories.push("FOUNDATION".to_owned());
        collapse_test.save(&path).unwrap();
        assert_eq!(Settings::load(&path).collapsed_categories, vec!["FOUNDATION".to_owned()]);
        let legacy = r#"{"mods_font_px":10.0}"#;
        std::fs::write(&path, legacy).unwrap();
        let migrated = Settings::load(&path);
        assert_eq!(migrated.mods_font_px, 14.0);
        assert_eq!(migrated.settings_version, Some(3));
        assert!(key_is(&Key::Character("M".into()), "m"));
        assert!(key_is(&Key::Character("=".into()), "+"));
        assert!(!key_is(&Key::Character("x".into()), "m"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn collection_slug_and_layout_helpers() {
        assert_eq!(
            collection_slug_from_input("iszwwe").as_deref(),
            Some("iszwwe")
        );
        assert_eq!(
            collection_slug_from_input("https://www.nexusmods.com/fallout4/collections/abc123?x=1")
                .as_deref(),
            Some("abc123")
        );
        assert_eq!(
            collection_slug_from_input("nxm://fallout4/collections/slug-1/revisions/42")
                .as_deref(),
            Some("slug-1")
        );
        assert_eq!(collection_slug_from_input("bad slug"), None);
        assert_eq!(collection_slug_from_input("nxm://fallout4/mods/1/files/2"), None);
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        let layout = collections_layout(1280.0, 800.0, 0);
        assert!(layout.x >= 0.0 && layout.y >= 0.0);
        assert!(layout.x + layout.width <= 1280.0);
        assert!(layout.y + layout.height <= 800.0);
        assert!(layout.max_rows >= 1);
        assert!(hit_rect(layout.install.0 + 1.0, layout.install.1 + 1.0, layout.install));
        let small = collections_layout(500.0, 360.0, 0);
        assert!(small.x >= 0.0 && small.y >= 0.0);
        assert!(small.x + small.width <= 500.0);
        assert!(small.y + small.height <= 360.0);
        assert!(small.actions[0].0 + small.actions[0].2 <= small.x + small.width);
        let warned = collections_layout(900.0, 620.0, 2);
        let rect = warned.warning_rect.expect("warning rect");
        assert_eq!(warned.warning_rows, 2);
        assert!(rect.0 >= warned.x && rect.0 + rect.2 <= warned.x + warned.width);
        assert!(warned.downloads_header_y > rect.1 + rect.3);
        assert!(warned.list_top > warned.downloads_header_y);
        for action in &warned.actions {
            assert!(action.0 >= warned.x && action.0 + action.2 <= warned.x + warned.width);
        }
        for (width, height) in [(1280.0, 800.0), (500.0, 360.0)] {
            let dialog = games_dialog_layout(width, height);
            assert!(dialog.x >= 0.0 && dialog.y >= 0.0);
            assert!(dialog.x + dialog.width <= width);
            assert!(dialog.y + dialog.height <= height);
            assert_eq!(dialog.max_rows, 3);
            for action in &dialog.actions {
                assert!(action.0 >= dialog.x && action.0 + action.2 <= dialog.x + dialog.width);
            }
            let (cx, cy, cw, ch) = dialog_close_button_rect(
                dialog.x,
                dialog.y,
                dialog.width,
                dialog.height,
            );
            assert!(cx >= dialog.x && cx + cw <= dialog.x + dialog.width);
            assert!(cy >= dialog.y && cy + ch <= dialog.y + dialog.height);
        }
        for (width, height) in [(1280.0, 800.0), (500.0, 360.0)] {
            let tools = collection_tools_layout(width, height);
            assert!(tools.x >= 0.0 && tools.y >= 0.0);
            assert!(tools.x + tools.width <= width);
            assert!(tools.y + tools.height <= height);
            assert!(tools.max_rows >= 2);
            assert!(tools.run.0 + tools.run.2 <= tools.x + tools.width);
            assert!(tools.cancel.0 >= tools.x);
            assert!(tools.details_top + 30.0 < tools.y + tools.height - 74.0);
        }
    }

    #[test]
    fn mod_search_matches_name_id_category_and_terms() {
        assert!(mod_search_matches(
            "",
            "CBBE",
            "abc",
            "VISUALS",
            "Models and Textures",
            "CBBE.zip"
        ));
        assert!(mod_search_matches(
            "cbbe",
            "CBBE Body",
            "abc",
            "VISUALS",
            "",
            ""
        ));
        assert!(mod_search_matches(
            "visuals cbbe",
            "CBBE Body",
            "abc",
            "VISUALS",
            "",
            ""
        ));
        assert!(mod_search_matches(
            "textures",
            "Outfit",
            "abc",
            "OUTFITS & APPEARANCE",
            "Models and Textures",
            ""
        ));
        assert!(mod_search_matches(
            "abc",
            "Outfit",
            "abc",
            "OUTFITS & APPEARANCE",
            "",
            ""
        ));
        assert!(mod_search_matches(
            "cbbe body",
            "CBBE Body",
            "abc",
            "OUTFITS",
            "",
            ""
        ));
        assert!(!mod_search_matches(
            "missing",
            "CBBE Body",
            "abc",
            "OUTFITS",
            "",
            ""
        ));
    }

    #[test]
    fn mod_checkbox_hit_only_targets_checkbox() {
        let panel = 300.0;
        assert!(mod_checkbox_hit(panel + 48.0, panel));
        assert!(mod_checkbox_hit(panel + 54.0, panel));
        assert!(mod_checkbox_hit(panel + 86.0, panel));
        assert!(!mod_checkbox_hit(panel + 40.0, panel));
        assert!(!mod_checkbox_hit(panel + 88.0, panel));
        assert!(!mod_checkbox_hit(panel + 150.0, panel));
    }

    #[test]
    fn import_dialog_filter_and_layout() {
        let mut dialog = ImportDialog {
            candidates: vec![
                ImportCandidate {
                    path: PathBuf::from("/tmp/a.nif"),
                    label: "[Armor Mod] Meshes/Armor/Piece.nif".to_owned(),
                },
                ImportCandidate {
                    path: PathBuf::from("/tmp/b.nif"),
                    label: "[Outfit Mod] Meshes/Clothes/Coat.nif".to_owned(),
                },
            ],
            filtered: Vec::new(),
            selected: 1,
            scroll: 0,
            filter: String::new(),
            message: String::new(),
        };
        refresh_import_filter(&mut dialog);
        assert_eq!(dialog.filtered.len(), 2);
        assert_eq!(dialog.selected, 1);
        dialog.filter = "armor coat".to_owned();
        refresh_import_filter(&mut dialog);
        assert!(dialog.filtered.is_empty());
        dialog.filter = "coat".to_owned();
        refresh_import_filter(&mut dialog);
        assert_eq!(dialog.filtered, vec![1]);
        assert_eq!(dialog.selected, 0);
        let layout = import_layout(1280.0, 800.0);
        assert!(layout.x >= 0.0 && layout.y >= 0.0);
        assert!(layout.x + layout.width <= 1280.0);
        assert!(layout.y + layout.height <= 800.0);
        assert!(layout.max_rows >= 1);
        assert!(hit_rect(layout.import.0 + 1.0, layout.import.1 + 1.0, layout.import));
        let small = import_layout(400.0, 300.0);
        assert!(small.x + small.width <= 400.0);
        assert!(small.y + small.height <= 300.0);
        assert!(small.import.0 >= small.x);
        assert!(small.cancel.0 + small.cancel.2 <= small.x + small.width);
    }

    #[test]
    fn mannequin_preset_auto_avoids_small_test_preset() {
        use modsmith_studio::slider::{Preset, ShapeAttribute, Slider, SliderDataRef, SliderSet};
        let slider = |name: &str| Slider {
            name: name.to_owned(),
            invert: false,
            hidden: false,
            zap: false,
            clamp: false,
            uv: false,
            default_value: 0.0,
            data: Vec::<SliderDataRef>::new(),
            big_value: None,
            small_value: None,
            zaptoggles: Vec::new(),
        };
        let body = SliderSet {
            name: "CBBE Body".to_owned(),
            data_folder: "CBBE".to_owned(),
            source_file: "CBBEBody.nif".to_owned(),
            output_path: "Meshes".to_owned(),
            output_file: "FemaleBody".to_owned(),
            gen_weights: false,
            prevent_morph_file: false,
            shapes: vec![ShapeAttribute { name: "CBBE".to_owned(), target: "CBBE".to_owned(), data_folder: None }],
            sliders: ["Breasts", "Waist", "Hips", "Butt", "Thighs", "Arms"]
                .into_iter()
                .map(slider)
                .collect(),
        };
        let preset = |name: &str, set: &str, pairs: &[(&str, f32)]| Preset {
            name: name.to_owned(),
            set: set.to_owned(),
            values: pairs
                .iter()
                .map(|(slider, value)| ((*slider).to_owned(), *value, "big".to_owned()))
                .collect(),
        };
        let presets = vec![
            preset("Demo Preset", "Demo Armor", &[("Breasts", 40.0), ("Arms", 20.0)]),
            preset(
                "CBBE Curvy",
                "CBBE Body",
                &[("Breasts", 30.0), ("Waist", 75.0), ("Hips", 20.0), ("Butt", 60.0), ("Thighs", 25.0)],
            ),
            preset("Ess", "CBBE Pussy", &[("Breasts", 36.0), ("Waist", 50.0), ("Hips", 15.0), ("Butt", 100.0), ("Thighs", 25.0), ("Arms", 25.0)]),
        ];
        // A small outfit test preset must not warp the body; game/body preset wins.
        assert_eq!(
            choose_mannequin_preset(&body, &presets, Some("Demo Preset"), None).as_deref(),
            Some("CBBE Curvy")
        );
        // A full outfit preset (Ess) still wins when explicitly selected for the outfit.
        assert_eq!(
            choose_mannequin_preset(&body, &presets, Some("Ess"), None).as_deref(),
            Some("Ess")
        );
        // Explicit mannequin preset and opt-out.
        assert_eq!(
            choose_mannequin_preset(&body, &presets, Some("Demo Preset"), Some("Ess")).as_deref(),
            Some("Ess")
        );
        assert_eq!(choose_mannequin_preset(&body, &presets, Some("CBBE Curvy"), Some("none")), None);
        // A tiny demo mannequin with only two synthetic sliders gets no wrong preset.
        let demo = SliderSet {
            name: "Demo Mannequin".to_owned(),
            data_folder: "DemoMannequin".to_owned(),
            source_file: "BodyOnly.nif".to_owned(),
            output_path: "Meshes".to_owned(),
            output_file: "BodyOnly".to_owned(),
            gen_weights: false,
            prevent_morph_file: false,
            shapes: Vec::new(),
            sliders: vec![slider("Demo Width"), slider("Demo Body Depth")],
        };
        let demo_presets = vec![preset(
            "Demo Preset",
            "Demo Armor",
            &[("Demo Width", 40.0), ("Demo Lift", 30.0), ("Demo Body Depth", 25.0)],
        )];
        assert_eq!(choose_mannequin_preset(&demo, &demo_presets, Some("Demo Preset"), None), None);
    }

    #[test]
    fn help_text_wraps_and_fits_dialog_width() {
        let font = FontAtlas::load_default();
        let ui = UiBuilder::new(&font);
        let line = "  File > Load Preset... (Ctrl+L or [L], or click the PRESET bar in the slider sidebar): pick/filter a preset; on an empty/static mannequin it sets the game/body";
        let wrapped = ui.wrap_text(line, 420.0, 1.1);
        assert!(wrapped.len() > 1);
        for row in &wrapped {
            assert!(
                ui.text_width(row, 1.1) <= 421.0,
                "wrapped row exceeds width: {row:?}"
            );
        }
        let fitted = ui.fit_text("CBBE Vanilla - Vault 111 Suit with a very long outfit name", 180.0, 1.0);
        assert!(fitted.ends_with("..."));
        assert!(ui.text_width(&fitted, 1.0) <= 181.0);
    }

    #[test]
    fn body_set_picker_prioritizes_body_and_filters() {
        assert!(set_is_body("CBBE Body", "CBBE"));
        assert!(set_is_body("CBBE NeverNude", "CBBE"));
        assert!(!set_is_body("CBBE Vanilla - Vault 111 Suit", "CBBE Vanilla"));
        let entries = vec![
            SetEntry {
                name: "CBBE Vanilla - Vault 111 Suit".to_owned(),
                folder: "CBBE Vanilla".to_owned(),
                shapes: 3,
                is_body: false,
            },
            SetEntry {
                name: "CBBE Body".to_owned(),
                folder: "CBBE".to_owned(),
                shapes: 1,
                is_body: true,
            },
        ];
        let order = vec![1, 0];
        let mut dialog = SetDialog {
            entries,
            order: order.clone(),
            filtered: order,
            selected: 0,
            scroll: 0,
            filter: "body".to_owned(),
            message: String::new(),
        };
        refresh_set_filter(&mut dialog);
        assert_eq!(dialog.filtered, vec![1]);
        dialog.filter = "vault".to_owned();
        refresh_set_filter(&mut dialog);
        assert_eq!(dialog.filtered, vec![0]);
    }

    #[test]
    fn batch_dialog_policies_and_labels() {
        assert_eq!(BATCH_CONFLICT_POLICIES, ["skip", "first", "last", "error"]);
        assert_eq!(BATCH_FIELD_COUNT, 10);
        assert!(BatchDialog::field_label(0).contains("Preset"));
        assert!(BatchDialog::field_label(0).contains("current Studio sliders"));
        assert!(BatchDialog::field_label(3).contains("Output"));
        assert!(BatchDialog::field_label(4).contains("First-person"));
        assert!(BatchDialog::field_label(5).contains("raw"));
        assert_eq!(BatchDialog::field_label(8), "BUILD BATCH");
        assert_eq!(BatchDialog::field_label(9), "CANCEL");
    }

    #[test]
    fn material_dialog_layout_fits_small_and_large_windows() {
        for (width, height) in [(640.0, 480.0), (1280.0, 800.0)] {
            let layout = material_dialog_layout(width, height);
            assert!(layout.x >= 0.0 && layout.width > 0.0);
            assert!(layout.x + layout.width <= width + 0.01);
            assert!(layout.slots_rows >= 1 && layout.library_rows >= 1);
            assert!(layout.slots_rect.0 + layout.slots_rect.2 <= layout.filter_rect.0 + 0.01);
            assert!(layout.slots_rect.1 + layout.slots_rect.3 <= height);
            assert!(layout.library_rect.1 + layout.library_rect.3 <= height);
            assert!(layout.preview_rect.0 >= 0.0 && layout.preview_rect.1 >= 30.0);
            assert!(layout.preview_rect.0 + layout.preview_rect.2 <= width + 0.01);
            assert!(layout.preview_rect.1 + layout.preview_rect.3 <= height);
            assert!(layout.slots_rect.1 >= layout.preview_rect.1 + layout.preview_rect.3);
            assert!(layout.filter_rect.0 >= layout.preview_rect.0 + layout.preview_rect.2);
            assert!(layout.workbench_rect.0 >= layout.toggle_rect.0 + layout.toggle_rect.2 - 0.01);
            assert!(layout.apply_rect.0 >= layout.workbench_rect.0 + layout.workbench_rect.2 - 0.01);
            assert!(layout.cancel_rect.0 + layout.cancel_rect.2 <= layout.x + layout.width);
            assert!(layout.apply_rect.1 + layout.apply_rect.3 <= height);
        }
    }

    #[test]
    fn mod_drag_autoscroll_triggers_near_window_edges() {
        let list_top = 170.0;
        let height = 1080.0;
        assert_eq!(mod_drag_scroll_direction(20.0, list_top, height), -1);
        assert_eq!(mod_drag_scroll_direction(list_top + 48.0, list_top, height), -1);
        assert_eq!(mod_drag_scroll_direction(400.0, list_top, height), 0);
        assert_eq!(
            mod_drag_scroll_direction(height - MOD_DRAG_SCROLL_MARGIN, list_top, height),
            1
        );
        assert_eq!(mod_drag_scroll_direction(height - 2.0, list_top, height), 1);
    }

    #[test]
    fn reorder_in_category_moves_before_and_after() {
        let list = vec!["A".to_owned(), "B".to_owned(), "C".to_owned()];
        assert_eq!(
            reorder_in_category(&list, "A", "C", false).unwrap(),
            vec!["B".to_owned(), "A".to_owned(), "C".to_owned()]
        );
        assert_eq!(
            reorder_in_category(&list, "A", "C", true).unwrap(),
            vec!["B".to_owned(), "C".to_owned(), "A".to_owned()]
        );
        assert_eq!(
            reorder_in_category(&list, "C", "A", false).unwrap(),
            vec!["C".to_owned(), "A".to_owned(), "B".to_owned()]
        );
        assert_eq!(
            reorder_in_category(&list, "C", "A", true).unwrap(),
            vec!["A".to_owned(), "C".to_owned(), "B".to_owned()]
        );
        assert!(reorder_in_category(&list, "A", "A", true).is_none());
        assert!(reorder_in_category(&list, "A", "X", true).is_none());
    }

    #[test]
    fn detects_texture_alpha_for_cutout() {
        assert!(!texture_has_cutout_alpha(&[10, 20, 30, 255, 40, 50, 60, 250]));
        assert!(texture_has_cutout_alpha(&[10, 20, 30, 255, 40, 50, 60, 127]));
        assert!(!texture_has_cutout_alpha(&[]));
    }

    #[test]
    fn lasso_point_in_polygon() {
        let square = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert!(point_in_polygon(5.0, 5.0, &square));
        assert!(!point_in_polygon(15.0, 5.0, &square));
        assert!(!point_in_polygon(-1.0, 5.0, &square));
        assert!(!point_in_polygon(5.0, 5.0, &[(0.0, 0.0), (10.0, 0.0)]));
        let triangle = [(0.0, 0.0), (20.0, 0.0), (0.0, 20.0)];
        assert!(point_in_polygon(2.0, 2.0, &triangle));
        assert!(!point_in_polygon(18.0, 18.0, &triangle));
    }

    #[test]
    fn cycles_dialog_profile_choices() {
        let names = vec!["fallout4".to_owned(), "cp2077".to_owned()];
        assert_eq!(cycle_dialog_profile("", &names, 1), "fallout4");
        assert_eq!(cycle_dialog_profile("fallout4", &names, 1), "cp2077");
        assert_eq!(cycle_dialog_profile("cp2077", &names, 1), "");
        assert_eq!(cycle_dialog_profile("", &names, -1), "cp2077");
        assert_eq!(cycle_dialog_profile("unknown", &names, 1), "fallout4");
    }

    #[test]
    fn parses_window_size_for_laptop_resolutions() {
        assert_eq!(parse_window_size("1024x600"), Some((1024.0, 600.0)));
        assert_eq!(parse_window_size(" 800X480 "), Some((800.0, 480.0)));
        assert_eq!(parse_window_size("100x100"), None);
        assert_eq!(parse_window_size("bad"), None);
        const { assert!(DIALOG_FONT_SCALE >= 1.15) };
    }

    #[test]
    fn merge_presets_deduplicates_name_and_set() {
        use modsmith_studio::slider::Preset;
        let mut target = vec![Preset {
            name: "Ess".to_owned(),
            set: "CBBE Pussy".to_owned(),
            values: vec![("Breasts".to_owned(), 36.0, "big".to_owned())],
        }];
        let extra = vec![
            Preset {
                name: "Ess".to_owned(),
                set: "CBBE Pussy".to_owned(),
                values: vec![("Breasts".to_owned(), 10.0, "big".to_owned())],
            },
            Preset {
                name: "Ess".to_owned(),
                set: "Other Body".to_owned(),
                values: Vec::new(),
            },
        ];
        merge_presets(&mut target, &extra);
        assert_eq!(target.len(), 2);
        assert_eq!(target[0].values[0].1, 36.0);
    }

    #[test]
    fn nexus_mod_input_parsing_and_layout() {
        assert_eq!(
            parse_nexus_mod_input("https://www.nexusmods.com/fallout4/mods/12345?tab=files&file_id=678"),
            Some(("fallout4".to_owned(), 12345, Some(678)))
        );
        assert_eq!(
            parse_nexus_mod_input("fallout4:12345:678"),
            Some(("fallout4".to_owned(), 12345, Some(678)))
        );
        assert_eq!(
            parse_nexus_mod_input("cyberpunk2077 12345"),
            Some(("cyberpunk2077".to_owned(), 12345, None))
        );
        assert_eq!(parse_nexus_mod_input("nxm://fallout4/mods/1/files/2"), None);
        assert_eq!(parse_nexus_mod_input("not a url"), None);
        let layout = nexus_layout(1280.0, 800.0);
        assert!(layout.x >= 0.0 && layout.y >= 0.0);
        assert!(layout.x + layout.width <= 1280.0);
        assert!(layout.y + layout.height <= 800.0);
        assert!(hit_rect(layout.fetch.0 + 1.0, layout.fetch.1 + 1.0, layout.fetch));
        assert!(hit_rect(layout.download.0 + 1.0, layout.download.1 + 1.0, layout.download));
        assert!(layout.fetch.0 + layout.fetch.2 <= layout.download.0);
        assert!(layout.download.0 + layout.download.2 <= layout.cancel.0);
        let small = nexus_layout(400.0, 300.0);
        assert!(small.x + small.width <= 400.0);
        assert!(small.y + small.height <= 300.0);
    }

    #[test]
    fn preset_import_destination_never_overwrites() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert_eq!(
            unique_preset_destination(dir, "CBBE.xml"),
            dir.join("CBBE.xml")
        );
        std::fs::write(dir.join("CBBE.xml"), b"a").unwrap();
        assert_eq!(
            unique_preset_destination(dir, "CBBE.xml"),
            dir.join("CBBE_2.xml")
        );
        std::fs::write(dir.join("CBBE_2.xml"), b"b").unwrap();
        assert_eq!(
            unique_preset_destination(dir, "CBBE.xml"),
            dir.join("CBBE_3.xml")
        );
        assert_eq!(
            unique_preset_destination(dir, "MyPreset"),
            dir.join("MyPreset")
        );
    }

    #[test]
    fn preset_dialog_filter_and_layout() {
        use modsmith_studio::slider::Preset;
        let presets = vec![
            Preset {
                name: "CBBE Curvy".to_owned(),
                set: "CBBE Body".to_owned(),
                values: vec![("Breasts".to_owned(), 30.0, "big".to_owned())],
            },
            Preset {
                name: "Ess".to_owned(),
                set: "CBBE Pussy".to_owned(),
                values: vec![("Breasts".to_owned(), 36.0, "big".to_owned())],
            },
        ];
        let mut dialog = PresetDialog {
            order: vec![0, 1],
            filtered: vec![0, 1],
            selected: 1,
            scroll: 0,
            filter: String::new(),
            message: String::new(),
        };
        refresh_preset_filter(&mut dialog, &presets);
        assert_eq!(dialog.filtered, vec![0, 1]);
        dialog.filter = "curvy".to_owned();
        refresh_preset_filter(&mut dialog, &presets);
        assert_eq!(dialog.filtered, vec![0]);
        dialog.filter = "pussy ess".to_owned();
        refresh_preset_filter(&mut dialog, &presets);
        assert_eq!(dialog.filtered, vec![1]);
        dialog.filter = "missing".to_owned();
        refresh_preset_filter(&mut dialog, &presets);
        assert!(dialog.filtered.is_empty());
        let layout = preset_layout(1280.0, 800.0);
        assert!(layout.x >= 0.0 && layout.y >= 0.0);
        assert!(layout.x + layout.width <= 1280.0);
        assert!(layout.y + layout.height <= 800.0);
        assert!(layout.max_rows >= 1);
        assert!(hit_rect(layout.browse.0 + 1.0, layout.browse.1 + 1.0, layout.browse));
        assert!(hit_rect(layout.load.0 + 1.0, layout.load.1 + 1.0, layout.load));
        assert!(layout.browse.0 + layout.browse.2 <= layout.load.0);
        assert!(layout.load.0 + layout.load.2 <= layout.cancel.0);
        let small = preset_layout(400.0, 300.0);
        assert!(small.x + small.width <= 400.0);
        assert!(small.y + small.height <= 300.0);
        assert!(small.cancel.0 + small.cancel.2 <= small.x + small.width);
    }

    #[test]
    fn fomod_dialog_toggle_semantics_and_layout() {
        use modsmith_core::fomod::{FomodGroup, FomodOption};
        let option = |name: &str| FomodOption {
            name: name.to_owned(),
            description: None,
            default_type: None,
            flags: Vec::new(),
            files: Vec::new(),
        };
        let steps = vec![FomodStep {
            name: "Step".to_owned(),
            visible: None,
            groups: vec![
                FomodGroup {
                    name: "Pick one".to_owned(),
                    kind: "SelectExactlyOne".to_owned(),
                    options: vec![option("A"), option("B")],
                },
                FomodGroup {
                    name: "Pick any".to_owned(),
                    kind: "SelectAny".to_owned(),
                    options: vec![option("C"), option("D")],
                },
                FomodGroup {
                    name: "Pick at least".to_owned(),
                    kind: "SelectAtLeastOne".to_owned(),
                    options: vec![option("E"), option("F")],
                },
                FomodGroup {
                    name: "All".to_owned(),
                    kind: "SelectAll".to_owned(),
                    options: vec![option("G")],
                },
            ],
        }];
        let mut dialog = FomodDialog {
            mod_id: "id".to_owned(),
            mod_name: "Mod".to_owned(),
            module_name: "Module".to_owned(),
            steps,
            selected: vec![vec![
                vec![true, false],
                vec![true, true],
                vec![true, false],
                vec![true],
            ]],
            cursor: 0,
            scroll: 0,
            message: String::new(),
        };
        assert_eq!(fomod_dialog_options(&dialog), 7);
        fomod_toggle_selected(&mut dialog, 1);
        assert_eq!(dialog.selected[0][0], vec![false, true]);
        fomod_toggle_selected(&mut dialog, 2);
        assert_eq!(dialog.selected[0][1], vec![false, true]);
        fomod_toggle_selected(&mut dialog, 4);
        assert_eq!(dialog.selected[0][2], vec![true, false]);
        fomod_toggle_selected(&mut dialog, 3);
        fomod_toggle_selected(&mut dialog, 6);
        assert_eq!(dialog.selected[0][3], vec![true]);
        let rows = fomod_rows(&dialog);
        assert!(matches!(rows.first(), Some(FomodRow::Step(_))));
        let layout = fomod_layout(1280.0, 800.0);
        assert!(layout.x >= 0.0 && layout.y >= 0.0);
        assert!(layout.x + layout.width <= 1280.0);
        assert!(layout.y + layout.height <= 800.0);
        assert!(layout.max_rows >= 1);
        assert!(hit_rect(layout.apply.0 + 1.0, layout.apply.1 + 1.0, layout.apply));
        let small = fomod_layout(400.0, 300.0);
        assert!(small.x + small.width <= 400.0);
        assert!(small.y + small.height <= 300.0);
        assert!(small.apply.0 >= small.x && small.cancel.0 + small.cancel.2 <= small.x + small.width);
    }

    #[test]
    fn compare_columns_follow_reference_rules() {
        let field = |signature: &str, data: &[u8]| CompareFieldData {
            signature: signature.to_owned(),
            data: data.to_vec(),
        };
        let columns = vec![
            CompareColumn {
                plugin_order: 1,
                plugin_name: "Fallout4.esm".to_owned(),
                is_base_game: true,
                fields: vec![field("EDID", b"Vanilla\0")],
            },
            CompareColumn {
                plugin_order: 2,
                plugin_name: "SettlementMod.esp".to_owned(),
                is_base_game: false,
                fields: vec![field("EDID", b"MySettlement\0"), field("DATA", b"\0")],
            },
            CompareColumn {
                plugin_order: 3,
                plugin_name: "Tweaks.esp".to_owned(),
                is_base_game: false,
                fields: vec![field("EDID", b"MySettlement\0"), field("DATA", b"\x01")],
            },
        ];

        // Base-game master: the selected source (last mod) is column 1/reference by default.
        let (ordered, reference_col, source_col, locked) =
            arrange_compare_columns("Fallout4.esm", columns.clone(), 3, None);
        assert!(!locked);
        assert_eq!(reference_col, 0);
        assert_eq!(source_col, 0);
        let names: Vec<&str> = ordered.iter().map(|column| column.plugin_name.as_str()).collect();
        assert_eq!(names, vec!["Tweaks.esp", "SettlementMod.esp", "Fallout4.esm"]);
        let rows = rebuild_compare_rows(&ordered, reference_col, source_col);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].cells, vec![Some(0), Some(0), Some(0)]);
        assert_eq!(rows[1].cells, vec![Some(1), Some(1), None]);
        assert_eq!(rows[1].source_field, Some(1));

        // Base-game master with an explicit reference mod: reference moves to column 1,
        // while the editable source stays in its own column.
        let (ordered, reference_col, source_col, locked) =
            arrange_compare_columns("Fallout4.esm", columns.clone(), 3, Some(2));
        assert!(!locked);
        assert_eq!(reference_col, 0);
        assert_eq!(ordered[0].plugin_name, "SettlementMod.esp");
        assert_eq!(ordered[1].plugin_name, "Tweaks.esp");
        assert_eq!(source_col, 1);

        // Non-base-game master: reference is always the master and cannot be cycled.
        let mut custom = columns;
        custom[0].plugin_name = "CustomMaster.esm".to_owned();
        custom[0].is_base_game = false;
        let (ordered, reference_col, source_col, locked) =
            arrange_compare_columns("CustomMaster.esm", custom, 3, Some(2));
        assert!(locked);
        assert_eq!(reference_col, 0);
        assert_eq!(ordered[0].plugin_name, "CustomMaster.esm");
        assert_eq!(ordered[2].plugin_name, "Tweaks.esp");
        assert_eq!(source_col, 2);
    }

    #[test]
    fn compare_dialog_copies_and_removes_fields_on_override_copy() {
        let field = |signature: &str, data: &[u8]| CompareFieldData {
            signature: signature.to_owned(),
            data: data.to_vec(),
        };
        let columns = vec![
            CompareColumn {
                plugin_order: 1,
                plugin_name: "Fallout4.esm".to_owned(),
                is_base_game: true,
                fields: vec![field("EDID", b"Vanilla\0"), field("DATA", b"\0")],
            },
            CompareColumn {
                plugin_order: 2,
                plugin_name: "Mod.esp".to_owned(),
                is_base_game: false,
                fields: vec![field("EDID", b"MySettlement\0")],
            },
        ];
        let field_rows = rebuild_compare_rows(&columns, 0, 1);
        assert_eq!(field_rows.len(), 2);
        assert_eq!(field_rows[1].source_field, None);
        let mut dialog = OverrideDialog {
            source_plugin_order: 2,
            source_plugin_name: "Mod.esp".to_owned(),
            source_plugin_path: String::new(),
            source_offset: 0,
            record_key: "Fallout4.esm:001234".to_owned(),
            signature: "CELL".to_owned(),
            flags_hex: "0x00000000".to_owned(),
            plugin_name: "Mod_Override.esp".to_owned(),
            base: None,
            append_to_base: false,
            new_plugin_name: "Mod_Override.esp".to_owned(),
            fields: vec![OverrideFieldState {
                signature: "EDID".to_owned(),
                original: b"MySettlement\0".to_vec(),
                data: b"MySettlement\0".to_vec(),
                text_mode: true,
                added: false,
            }],
            owner_name: "Fallout4.esm".to_owned(),
            columns,
            field_rows,
            reference_col: 0,
            reference_locked: false,
            source_col: 1,
            selected: 2,
            scroll: 0,
            edit_buffer: None,
            add_buffer: None,
            message: String::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        };
        let (message, new_index) = add_missing_field_to_source(&mut dialog, 1).unwrap();
        assert!(message.contains("copied missing field"));
        assert_eq!(new_index, 1);
        assert_eq!(dialog.fields.len(), 2);
        assert_eq!(dialog.fields[1].signature, "DATA");
        assert!(dialog.fields[1].added);
        assert_eq!(dialog.fields[1].data, b"\0");
        assert_eq!(dialog.columns[1].fields.len(), 2);
        assert_eq!(dialog.field_rows[1].source_field, Some(1));
        let (_, after_delete) = delete_override_field(&mut dialog, 1).unwrap();
        assert_eq!(after_delete, 1);
        assert_eq!(dialog.fields.len(), 1);
        assert_eq!(dialog.columns[1].fields.len(), 1);
        assert_eq!(dialog.field_rows[1].source_field, None);

        let (copy_message, copied_index) = copy_reference_field_to_source(&mut dialog, 1).unwrap();
        assert!(copy_message.contains("copied field"));
        assert_eq!(copied_index, 1);
        assert_eq!(dialog.fields.len(), 2);
        assert_eq!(dialog.fields[1].signature, "DATA");
        assert_eq!(dialog.fields[1].data, b"\0");
        assert!(dialog.fields[1].added);

        let snapshot = override_snapshot(&dialog);
        dialog.fields[0].data = b"Edited Settlement\0".to_vec();
        dialog.undo_stack.push(snapshot);
        dialog.redo_stack.clear();
        assert!(undo_override(&mut dialog));
        assert_eq!(dialog.fields[0].data, b"MySettlement\0");
        assert!(redo_override(&mut dialog));
        assert_eq!(dialog.fields[0].data, b"Edited Settlement\0");
    }

    #[test]
    fn parses_added_override_fields() {
        assert_eq!(
            parse_added_override_field("FULL:text:Hello World").unwrap(),
            ("FULL".to_owned(), b"Hello World\0".to_vec(), true)
        );
        assert_eq!(
            parse_added_override_field("DATA:00 01 02").unwrap(),
            ("DATA".to_owned(), vec![0x00, 0x01, 0x02], false)
        );
        assert_eq!(
            parse_added_override_field("DATA:hex:").unwrap(),
            ("DATA".to_owned(), Vec::new(), false)
        );
        assert!(parse_added_override_field("XXXX:00").is_err());
        assert!(parse_added_override_field("TOOLONG:00").is_err());
        assert!(parse_added_override_field("DATA:xyz").is_err());
        assert!(parse_added_override_field("DATA").is_err());
    }
}

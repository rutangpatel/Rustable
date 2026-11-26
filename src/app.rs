#[path = "settings.rs"]
mod settings;
#[path = "query_protection.rs"]
mod query_protection;
#[cfg(unix)]
pub(crate) mod matrix_edit;
#[cfg(all(test, unix))]
#[path = "app/matrix_connections_tests.rs"]
mod matrix_connections_tests;
#[cfg(unix)]
mod matrix;
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "qa")))]
#[path = "result_pages_qa.rs"]
mod result_pages_qa;
use crate::controls::rounded_action_buttons;
use web_time::Instant;
#[path = "bulk_rows.rs"]
mod bulk_rows;
#[path = "change_history.rs"]
mod change_history;
#[path = "navigation_confirmation.rs"]
mod navigation_confirmation;
#[path = "transaction_indicator.rs"]
mod transaction_indicator;
#[path = "navigator.rs"]
pub(crate) mod navigator;
#[path = "query_history.rs"]
mod query_history;
#[cfg(any(test, feature = "qa"))]
#[path = "query_layout_qa.rs"]
mod query_layout_qa;
#[path = "query_library.rs"]
mod query_library;
#[path = "query_monitor.rs"]
mod query_monitor;
#[path = "query_result_tabs.rs"]
mod query_result_tabs;
#[path = "explorer.rs"]
mod explorer;
#[path = "table_export.rs"]
mod table_export;
#[path = "table_tabs.rs"]
mod table_tabs;
#[path = "schema_refresh.rs"]
mod schema_refresh;
use navigation_confirmation::{NavigationAction, NavigationConfirmation};
#[cfg(target_arch = "wasm32")]
#[path = "browser_files.rs"]
mod browser_files;
#[path = "connections.rs"]
mod connections;
#[path = "csv_mapping.rs"]
mod csv_mapping;
#[path = "inserts.rs"]
mod inserts;
#[path = "pane_toggles.rs"]
mod pane_toggles;
#[path = "result_share.rs"]
mod result_share;
#[path = "row_copy.rs"]
mod row_copy;
#[path = "row_selection.rs"]
mod row_selection;
use crate::db::{self, Browse, Column, Command, Grid, Object, Payload, Worker};
use crate::db::{Change, ChangePlan, Value};
use eframe::egui::{self, Color32, RichText, Stroke, TextEdit};
use egui_extras::{Column as TableColumn, TableBuilder};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
};

// A non-modal notification: errors remain available until explicitly dismissed.
fn error_toast(ctx: &egui::Context, error: &str, actions: impl FnOnce(&mut egui::Ui)) -> bool {
    let mut dismissed = false;
    egui::Area::new(egui::Id::new("error-notification"))
        .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -48.0])
        .order(egui::Order::Foreground).movable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(14)
                .corner_radius(8)
                .show(ui, |ui| {
                    ui.set_width((ctx.content_rect().width() - 64.0).clamp(120.0, 420.0));
                    ui.horizontal(|ui| {
                        ui.colored_label(ui.visuals().error_fg_color, "Unable to complete action");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            dismissed = ui
                                .small_button("×")
                                .on_hover_text("Dismiss error")
                                .clicked();
                        });
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height((ctx.content_rect().height() * 0.35).clamp(60.0, 220.0))
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(error).wrap().selectable(true));
                        });
                    actions(ui);
                });
        });
    dismissed
}

pub(crate) const BLUE: Color32 = Color32::from_rgb(50, 104, 224);
const MUTED: Color32 = Color32::from_rgb(125, 137, 156);
const GREEN: Color32 = Color32::from_rgb(40, 145, 110);

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct ConnectionStyle {
    environment: String,
    color: [u8; 3],
}
impl Default for ConnectionStyle {
    fn default() -> Self {
        Self {
            environment: "Local".into(),
            color: [44, 111, 80],
        }
    }
}

/// Editor SQL held back until the user confirms its destructive statements.
struct DestructiveRun {
    tab_id: u64,
    invalidate_tables: Vec<String>,
    sql: String,
    source: (String, usize),
    findings: Vec<crate::sql::destructive::Finding>,
    skip_for_session: bool,
}

/// Stable saved-profile identity for a live session. Endpoint strings are not IDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProfileIdentity {
    pub(crate) id: crate::connection_profiles::ProfileId,
    name: String,
    environment: String,
    color: [u8; 3],
}
impl From<&crate::connection_profiles::Profile> for ProfileIdentity {
    fn from(profile: &crate::connection_profiles::Profile) -> Self {
        Self {
            id: profile.id,
            name: profile.name.clone(),
            environment: profile.environment.clone(),
            color: profile.color,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    recent: Vec<PathBuf>,
    saved_connections: crate::connection_profiles::ConnectionProfiles,
    connections_migrated: bool,
    history: Vec<String>,
    query_history: Vec<query_history::Entry>,
    favorites: Vec<String>,
    query_directory: Option<PathBuf>,
    appearance: Appearance,
    touch_id: bool,
    // Legacy sessions stored only SQL strings. Read them once during migration.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    queries: Vec<String>,
    documents: Vec<QueryDocument>,
    closed_documents: Vec<QueryDocument>,
    window_documents: Vec<QueryDocument>,
    connection_styles: std::collections::HashMap<String, ConnectionStyle>,
    activity_visible: bool,
    sidebar_hidden: bool,
    column_widths: crate::column_widths::ColumnWidths,
    pane_sizes: crate::pane_sizes::PaneSizes,
    redis_browser: crate::redis_preferences::Preferences,
    page_size: usize,
    result_share: result_share::Options,
}

/// Session data contains drafts, never query results. A clean file uses `sql`
/// as its baseline, avoiding a second serialized copy of large scripts.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct QueryDocument {
    scope: Option<String>,
    sql: String,
    path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved_sql: Option<String>,
    closed: bool,
}
impl QueryDocument {
    fn recoverable(&self) -> bool {
        !self.sql.trim().is_empty() || self.path.is_some()
    }
    fn capture(tab: &QueryTab) -> Self {
        Self {
            scope: tab.draft_scope.clone(),
            sql: tab.sql.clone(),
            path: tab.source_path.clone(),
            saved_sql: tab
                .saved_sql
                .as_ref()
                .filter(|saved| ***saved != tab.sql)
                .map(|saved| (**saved).clone()),
            closed: !tab.open,
        }
    }
    fn restore(self) -> QueryTab {
        let mut tab = QueryTab::new(self.sql);
        tab.draft_scope = self.scope;
        if let Some(path) = self.path {
            let baseline = self.saved_sql.unwrap_or_else(|| tab.sql.clone());
            tab.saved(path, baseline);
        }
        tab.open = !self.closed;
        tab
    }
}

// Preserve the first editor per connection/database, including an intentionally
// empty scratchpad so another tab cannot silently take its place.
fn single_scratchpads(documents: Vec<QueryDocument>) -> Vec<QueryDocument> {
    let mut seen = std::collections::HashSet::new();
    documents.into_iter().filter(|document| seen.insert(document.scope.clone())).collect()
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Appearance {
    #[default]
    System,
    Light,
    Dark,
    SolarizedLight,
    SolarizedDark,
}
impl Appearance {
    const ALL: [Self; 5] = [Self::System, Self::Light, Self::Dark, Self::SolarizedLight, Self::SolarizedDark];

    fn solarized(self) -> bool { matches!(self, Self::SolarizedLight | Self::SolarizedDark) }
    fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::SolarizedLight => "Solarized Light",
            Self::SolarizedDark => "Solarized Dark",
        }
    }
    fn preference(self) -> egui::ThemePreference {
        match self {
            Self::System => egui::ThemePreference::System,
            Self::Light | Self::SolarizedLight => egui::ThemePreference::Light,
            Self::Dark | Self::SolarizedDark => egui::ThemePreference::Dark,
        }
    }
}

#[derive(Default, PartialEq, Clone, Copy)]
enum ResultView { #[default] Data, Message, Chart }

struct QueryTab {
    draft_scope: Option<String>,
    completion: crate::completion::Completion,
    open: bool,
    id: u64,
    sql: String,
    source_name: Option<String>,
    source_path: Option<PathBuf>,
    saved_sql: Option<Arc<String>>,
    dirty: bool,
    grid: Arc<Grid>,
    results: Vec<Arc<Grid>>,
    result_index: usize,
    result_view: ResultView,
    chart: crate::result_chart::Chart,
    formatter: crate::sql_format::Formatter,
    result_error: Option<String>,
    execution_source: Option<(String, usize)>,
    error_highlight: Option<std::ops::Range<usize>>,
    result_search: crate::result_search::Search,
    result_pages: crate::result_pages::Pages,
    result_grid_focus: Option<egui::Id>,
    /// SQL sent for the latest run, kept only until its reply arrives.
    executed_sql: Option<String>,
    /// Base table whose rows the single current result exactly reproduces.
    edit_target: Option<crate::result_edit::Target>,
    pins: crate::result_pins::Pins,
    selected_pin: Option<usize>,
    cursor: std::ops::Range<usize>,
    focus_editor: bool,
    search: crate::find::Search,
}
impl QueryTab {
    fn remove_pin(&mut self, index: usize) {
        self.pins.items.remove(index);
        if self.selected_pin == Some(index) {
            self.result_search.cancel();
            self.selected_pin = None;
            self.grid = self.results.get(self.result_index).cloned().unwrap_or_default();
            self.result_pages = Default::default();
        } else if let Some(selected) = &mut self.selected_pin && *selected > index {
            *selected -= 1;
        }
    }
    fn refresh_dirty(&mut self) {
        self.error_highlight = None;
        self.execution_source = None;
        self.dirty = self
            .saved_sql
            .as_ref()
            .is_some_and(|saved| **saved != self.sql);
    }
    fn saved(&mut self, path: PathBuf, sql: String) {
        self.source_name = path.file_name().map(|s| s.to_string_lossy().into_owned());
        self.source_path = Some(path);
        self.saved_sql = Some(Arc::new(sql));
        self.refresh_dirty();
    }
    // Keep an internal slot for editor state without opening a workspace tab.
    fn dormant() -> Self {
        let mut tab = Self::new(String::new());
        tab.open = false;
        tab
    }

    fn new(sql: String) -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            draft_scope: None,
            completion: Default::default(),
            open: true,
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            sql,
            source_name: None,
            source_path: None,
            saved_sql: None,
            dirty: false,
            grid: Arc::default(),
            results: Vec::new(),
            result_index: 0,
            result_view: ResultView::Data,
            chart: Default::default(),
            formatter: Default::default(),
            result_error: None,
            execution_source: None,
            error_highlight: None,
            result_search: Default::default(),
            result_pages: Default::default(),
            result_grid_focus: None,
            executed_sql: None,
            edit_target: None,
            pins: Default::default(),
            selected_pin: None,
            cursor: 0..0,
            focus_editor: true,
            search: Default::default(),
        }
    }
}
#[derive(PartialEq, Clone, Copy)]
enum View {
    Data,
    Structure,
    Indexes,
    Triggers,
    Changes,
    Query,
}
enum Pending {
    Connect(Option<PathBuf>),
    ConnectProfile {
        recent: Option<PathBuf>,
        identity: ProfileIdentity,
    },
    Table,
    Schema,
    Query(usize),
    Export,
    ImportMetadata,
    Import,
    Plan(bool),
    /// Shows the SQL for these changes without opening the review.
    PlanPreview(Vec<Change>),
    Apply,
}
enum FileAction {
    #[cfg(target_arch = "wasm32")]
    BrowserDatabase(String, Vec<u8>),
    #[cfg(target_arch = "wasm32")]
    BrowserCsv(PathBuf, Arc<db::csv_preview::Source>),
    #[cfg(target_arch = "wasm32")]
    BrowserExportDone(Result<String, String>),
    #[cfg(target_arch = "wasm32")]
    BrowserScript(String, String),
    #[cfg(target_arch = "wasm32")]
    BrowserDownload(String),
    QueryDirectory(PathBuf),
    QueryLibraryError(String),
    ProfilePath(u64, connections::ProfileFile, PathBuf),
    OpenScript(PathBuf),
    SaveScript(PathBuf, String, u64, Option<crate::script_file::SaveSource>),
    PreviewCsv(PathBuf),
    Open(PathBuf),
    Export(PathBuf, Arc<Grid>, db::ExportFormat),
    ExportTable(PathBuf, Browse, String, db::ExportFormat),
    #[cfg(not(target_arch = "wasm32"))]
    SidebarExportDestination(u64, Option<PathBuf>),
}
#[derive(Clone)]
struct CellEdit {
    bulk_rows: Vec<(Vec<Value>, Value)>,
    bulk_changed: bool,
    undo_initialized: bool,
    insert_id: Option<u64>,
    advance: i8,
    table: String,
    row: Vec<Value>,
    original_value: Value,
    column: String,
    text: String,
    kind: usize,
    focus: bool,
    inspector: bool,
}

struct IndexDraft {
    table: String,
    name: String,
    available_columns: Vec<String>,
    keys: Vec<(String, bool)>,
    unique: bool,
    /// Editing stages a drop of this index plus the new definition.
    replaces: Option<String>,
}

/// A foreign key being defined in the Modify table dialog. `pairs` are (local column, referenced column).
struct ForeignKeyDraft {
    name: String,
    ref_table: String,
    pairs: Vec<(String, String)>,
    /// Indexes into `db::FOREIGN_KEY_ACTIONS`.
    on_delete: usize,
    on_update: usize,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum ModifyTab { Columns, Indexes, ForeignKeys }

/// The DataGrip-style Modify table dialog. Edits are staged as they are made;
/// `baseline` is what was staged on opening, so Cancel can put it back.
struct ModifyTable {
    table: String,
    tab: ModifyTab,
    baseline: Vec<Change>,
    /// Undo-history position when the dialog opened; Cancel rewinds to it.
    history_position: usize,
    foreign_key: Option<ForeignKeyDraft>,
}

struct AlterDraft {
    table: String,
    column: String,
    data_type: String,
    original_type: String,
    not_null: bool,
    original_not_null: bool,
    default_kind: usize,
    default_text: String,
    error: Option<String>,
}
impl AlterDraft {
    fn change(&self) -> Result<Change, String> {
        let default = match self.default_kind {
            0 => None,
            1 => Some(None),
            2 => Some(Some(Value::Null)),
            3 => Some(Some(Value::Integer(
                self.default_text
                    .parse::<i64>()
                    .map_err(|e| e.to_string())?,
            ))),
            4 => Some(Some(Value::Real(
                self.default_text
                    .parse::<f64>()
                    .map_err(|e| e.to_string())?,
            ))),
            _ => Some(Some(Value::Text(self.default_text.clone()))),
        };
        Ok(Change::AlterColumn {
            table: self.table.clone(),
            column: self.column.clone(),
            data_type: (self.data_type != self.original_type).then(|| self.data_type.clone()),
            not_null: (self.not_null != self.original_not_null).then_some(self.not_null),
            default,
        })
    }
}

struct ColumnDraft {
    table: String,
    name: String,
    data_type: String,
    not_null: bool,
    default_kind: usize,
    default_text: String,
    error: Option<String>,
}
impl ColumnDraft {
    fn definition(&self) -> Result<db::ColumnDefinition, String> {
        let default = match self.default_kind {
            0 => None,
            1 => Some(Value::Null),
            2 => Some(Value::Integer(
                self.default_text
                    .parse::<i64>()
                    .map_err(|e| e.to_string())?,
            )),
            3 => Some(Value::Real(
                self.default_text
                    .parse::<f64>()
                    .map_err(|e| e.to_string())?,
            )),
            _ => Some(Value::Text(self.default_text.clone())),
        };
        if self.name.trim().is_empty() || self.data_type.trim().is_empty() {
            return Err("Enter a column name and data type.".into());
        }
        Ok(db::ColumnDefinition {
            name: self.name.clone(),
            data_type: self.data_type.clone(),
            not_null: self.not_null,
            default,
        })
    }
}

/// One row of the "New table" column grid.
#[derive(Clone, Debug, PartialEq)]
struct NewTableColumn {
    name: String,
    data_type: String,
    not_null: bool,
    /// Blank: no default. `NULL`, a number, or else text, taken literally.
    default: String,
    pk: bool,
}
impl NewTableColumn {
    fn default_value(&self) -> Option<Value> {
        let text = self.default.trim();
        if text.is_empty() { None }
        else if text.eq_ignore_ascii_case("null") { Some(Value::Null) }
        // 'quoted' is always text; bare numbers only when they print back unchanged (so 007 and 1e5 stay text).
        else if text.len() >= 2 && text.starts_with('\'') && text.ends_with('\'') { Some(Value::Text(text[1..text.len() - 1].replace("''", "'"))) }
        else if let Ok(number) = text.parse::<i64>() && number.to_string() == text { Some(Value::Integer(number)) }
        else if let Ok(number) = text.parse::<f64>() && number.is_finite() && number.to_string() == text { Some(Value::Real(number)) }
        else { Some(Value::Text(self.default.clone())) }
    }
}

struct NewTableDraft {
    name: String,
    columns: Vec<NewTableColumn>,
    error: Option<String>,
}
impl NewTableDraft {
    fn new(engine: &str) -> Self {
        let data_type = match engine { "PostgreSQL" => "integer", "SQLite" => "INTEGER", _ => "INT" };
        Self { name: String::new(), error: None,
            columns: vec![NewTableColumn { name: "id".into(), data_type: data_type.into(), not_null: true, default: String::new(), pk: true }] }
    }
    /// The change to stage for the table key `table`; the same checks the drivers repeat at review.
    fn change(&self, table: String) -> Result<Change, String> {
        if self.name.trim().is_empty() { return Err("Enter a table name.".into()); }
        let change = Change::CreateTable {
            table,
            columns: self.columns.iter().map(|c| db::ColumnDefinition {
                name: c.name.trim().to_owned(), data_type: c.data_type.trim().to_owned(), not_null: c.not_null || c.pk, default: c.default_value() }).collect(),
            primary_key: self.columns.iter().filter(|c| c.pk).map(|c| c.name.trim().to_owned()).collect(),
        };
        db::validate_table_changes(std::slice::from_ref(&change))?;
        Ok(change)
    }
}

struct RenameTableDraft {
    /// The catalog key the change is staged under.
    table: String,
    current: String,
    to: String,
    error: Option<String>,
}

/// Client-side DDL for the dialog: a convenience view of what is staged. The reviewed plan is authoritative.
fn new_table_preview(engine: &str, sql_name: &str, columns: &[NewTableColumn]) -> String {
    let mysql = matches!(engine, "MySQL" | "MariaDB");
    let quote = |name: &str| if mysql { format!("`{}`", name.replace('`', "``")) } else { format!("\"{}\"", name.replace('"', "\"\"")) };
    let mut lines: Vec<String> = columns.iter().map(|c| {
        let mut line = format!("{} {}", quote(c.name.trim()), c.data_type.trim());
        if c.not_null || c.pk { line.push_str(" NOT NULL"); }
        match c.default_value() {
            None => {}
            Some(Value::Text(text)) => line.push_str(&format!(" DEFAULT '{}'", text.replace('\'', "''"))),
            Some(Value::Null) => line.push_str(" DEFAULT NULL"),
            Some(value) => line.push_str(&format!(" DEFAULT {}", db::display(&value))),
        }
        line
    }).collect();
    let keys: Vec<String> = columns.iter().filter(|c| c.pk).map(|c| quote(c.name.trim())).collect();
    if !keys.is_empty() { lines.push(format!("PRIMARY KEY ({})", keys.join(", "))); }
    format!("CREATE TABLE {sql_name} (\n  {}\n){};", lines.join(",\n  "), if mysql { " ENGINE=InnoDB" } else { "" })
}

pub struct Rustable {
    #[cfg(unix)]
    matrix: Option<crate::matrix::Bridge>,
    child_window: bool,
    draft_scope: Option<String>,
    recover_next_window: bool,
    show_recovered_on_connect: bool,
    shared_preferences_revision: u64,
    shared_preferences_dirty: bool,
    manager_requested: bool,
    window_requests: Vec<crate::session_windows::WindowRequest>,
    connection_manager: connections::Manager,
    #[cfg(target_arch = "wasm32")]
    redis_demo_active: bool,
    redis_workspace: Option<crate::redis_workspace::Workspace>,
    language: crate::editor_language::LanguageSession,
    active_profile: Option<ProfileIdentity>,
    profiles_revision: u64,
    worker: Worker,
    prefs: Preferences,
    pending: Option<Pending>,
    started: Instant,
    label: String,
    engine: String,
    session_dialect: Option<crate::sql::Dialect>,
    schemas: db::SchemaCatalog,
    connected_database: Option<String>,
    table_display_name: Option<(String, String)>,
    objects: Vec<Object>,
    sidebar_selection: table_export::Selection,
    sidebar_expanded: std::collections::HashSet<String>,
    sidebar_cursor: Option<String>,
    sidebar_keys: bool,
    sidebar_keys_ctx: Option<(View, Option<u64>, usize)>,
    sidebar_scroll_to: Option<f32>,
    sidebar_export: Option<table_export::Dialog>,
    result_share: Option<result_share::Dialog>,
    sidebar_export_epoch: u64,
    browse: Browse,
    columns: Vec<Column>,
    details_loaded: bool,
    details_requested: bool,
    indexes: Vec<db::Index>,
    triggers: Vec<Object>,
    foreign_keys: Vec<db::foreign_keys::ForeignKey>,
    table_tabs: Vec<table_tabs::TableTab>,
    active_table_tab: Option<u64>,
    next_table_tab_id: u64,
    selected_index: Option<usize>,
    /// Every selected index row; `selected_index` stays the anchor for the inspector.
    selected_indexes: std::collections::BTreeSet<usize>,
    table: Arc<Grid>,
    table_loaded: bool,
    tabs: Vec<QueryTab>,
    closed_tabs: Vec<QueryTab>,
    window_recovery: Vec<QueryTab>,
    tab: usize,
    view: View,
    search: String,
    filter: String,
    filters_visible: bool,
    focus_filter: bool,
    focus_page_grid: bool,
    filter_column: String,
    filter_rules: Vec<db::filters::Filter>,
    filter_rules_table: String,
    filter_rules_original: Vec<Option<db::filters::Filter>>,
    paste_requested: bool,
    safe: bool,
    protection: query_protection::Protection,
    settings_open: bool,
    destructive_confirm: Option<DestructiveRun>,
    close_table_confirmation: Option<u64>,
    navigation_confirmation: Option<NavigationConfirmation>,
    /// "Don't ask again" for non-production connections; reset on every connect.
    skip_destructive_confirm: bool,
    status: String,
    error: Option<String>,
    selected: Option<usize>,
    row_selection: row_selection::RowSelection,
    saved_selection: Option<(String, Vec<(String, Value)>)>,
    selected_column: Option<usize>,
    selected_columns: std::collections::BTreeSet<usize>,
    structure_search: String,
    structure_search_seen: String,
    field_search: String,
    csv_preview: Option<db::csv_preview::Preview>,
    csv_mapping: csv_mapping::Mapping,
    csv_empty_as_null: bool,
    csv_postgres_inserts: bool,
    csv_review: Option<(db::csv_import::Request, Vec<String>)>,
    inspector: bool,
    history: bool,
    query_library: query_library::Library,
    #[cfg(target_arch = "wasm32")]
    browser_export: std::cell::RefCell<Option<crate::browser_jobs::Handle>>,
    navigator: navigator::Navigator,
    query_monitor: query_monitor::QueryMonitor,
    ddl_preview: Option<(String, String)>,
    json_editor: Option<crate::json_editor::JsonEditor>,
    date_picker: Option<crate::date_picker::DatePicker>,
    activity: std::collections::VecDeque<String>,
    last_operation_ms: Option<f64>,
    query_completion: Option<crate::query_notification::Outcome>,
    sidebar_section: usize,
    compact_panel: u8,
    history_search: String,
    history_selected: Option<usize>,
    connections: bool,
    edit: Option<CellEdit>,
    changes: Vec<Change>,
    change_history: change_history::ChangeHistory,
    review: Option<ChangePlan>,
    review_sql: Vec<String>,
    changes_preview: Option<(Vec<Change>, Vec<String>)>,
    changes_preview_error: Option<(Vec<Change>, String)>,
    rename: Option<(String, String)>,
    rename_inline: bool,
    rename_focus: bool,
    add_column: Option<ColumnDraft>,
    alter_column: Option<AlterDraft>,
    index_draft: Option<IndexDraft>,
    new_table: Option<NewTableDraft>,
    table_rename: Option<RenameTableDraft>,
    modify_table: Option<ModifyTable>,
    files_tx: mpsc::Sender<FileAction>,
    files_rx: mpsc::Receiver<FileAction>,
    frame_ms: f32,
}

impl Rustable {
    fn refresh_profile_identity_from(
        profiles: &crate::connection_profiles::ConnectionProfiles,
        identity: &mut ProfileIdentity,
    ) {
        if let Some(profile) = profiles.profile(identity.id) {
            *identity = ProfileIdentity::from(profile);
        }
        // Removing a saved profile does not rename or disconnect its live session.
    }
    fn profiles_changed(&mut self) {
        self.profiles_revision = self.profiles_revision.wrapping_add(1);
        if let Some(identity) = &mut self.active_profile {
            Self::refresh_profile_identity_from(&self.prefs.saved_connections, identity);
        }
        if let Some(Pending::ConnectProfile { identity, .. }) = &mut self.pending {
            Self::refresh_profile_identity_from(&self.prefs.saved_connections, identity);
        }
    }
    pub(crate) fn sync_window_profile(&self, child: &mut Self) -> bool {
        if child.profiles_revision == self.profiles_revision {
            return false;
        }
        if let Some(identity) = &mut child.active_profile {
            Self::refresh_profile_identity_from(&self.prefs.saved_connections, identity);
        }
        if let Some(Pending::ConnectProfile { identity, .. }) = &mut child.pending {
            Self::refresh_profile_identity_from(&self.prefs.saved_connections, identity);
        }
        child.profiles_revision = self.profiles_revision;
        true
    }
    fn active_connection_style(&self) -> ConnectionStyle {
        self.active_profile
            .as_ref()
            .map(|identity| ConnectionStyle {
                environment: identity.environment.clone(),
                color: identity.color,
            })
            .unwrap_or_else(|| {
                self.prefs
                    .connection_styles
                    .get(&self.label)
                    .cloned()
                    .unwrap_or_default()
            })
    }
    pub(crate) fn active_connection_name(&self) -> &str {
        if let Some(identity) = &self.active_profile {
            return &identity.name;
        }
        if self.label.contains("in memory") {
            return "Studio demo";
        }
        std::path::Path::new(&self.label)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&self.label)
    }

    pub(crate) fn take_window_requests(&mut self) -> Vec<crate::session_windows::WindowRequest> {
        let mut requests = std::mem::take(&mut self.window_requests);
        if let Some(first) = requests.first_mut() {
            first.recover_sql = std::mem::take(&mut self.recover_next_window);
        }
        requests
    }
    pub(crate) fn manager_shortcut(&mut self, ctx: &egui::Context) {
        #[cfg(unix)]
        if self.matrix_interaction_locked() || self.matrix_connector_open() { return; }
        if crate::session_windows::close_confirmation_open(ctx) { return; }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::N)) {
            if self.child_window {
                self.manager_requested = true;
            } else {
                self.connections = true;
            }
        }
    }
    /// The launcher owns preferences and recovery; it never renders a database workspace.
    pub(crate) fn render_launcher(&mut self, ctx: &egui::Context) -> bool {
        self.settings_shortcut(ctx);
        self.poll();
        self.manager_shortcut(ctx);
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::W)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.connections = true;
        self.connections_window(ctx);
        self.settings_window(ctx);
        #[cfg(unix)]
        self.matrix_connector_dialog(ctx);
        false
    }
    /// Keeps launcher background work moving while a workspace occupies the window.
    pub(crate) fn poll_launcher(&mut self) {
        self.poll();
    }
    pub(crate) fn take_manager_request(&mut self) -> bool {
        std::mem::take(&mut self.manager_requested)
    }
    pub(crate) fn open_connection_manager(&mut self) {
        self.connections = true;
    }
    pub(crate) fn active_profile_id(&self) -> Option<crate::connection_profiles::ProfileId> {
        self.active_profile.as_ref().map(|profile| profile.id)
    }
    pub(crate) fn select_manager_profile(&mut self, id: Option<crate::connection_profiles::ProfileId>) {
        if let Some(id) = id {
            self.connection_manager.reveal_profile(id, &self.prefs.saved_connections);
        }
    }

    pub(crate) fn window_error(&mut self, message: &str) {
        self.error = Some(message.into());
    }
    pub(crate) fn workspace_color(&self) -> Color32 {
        let color = self.active_connection_style().color;
        Color32::from_rgb(color[0], color[1], color[2])
    }
    pub(crate) fn workspace_database(&self) -> Option<&str> { self.connected_database.as_deref() }
    pub(crate) fn has_connection(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(workspace) = &self.redis_workspace { return workspace.connected; }
        !self.engine.is_empty()
    }
    pub(crate) fn close_blocked(&self) -> bool {
        self.close_work_blocked() || self.has_pending_edits()
    }
    pub(crate) fn close_work_blocked(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.redis_workspace.as_ref().is_some_and(|workspace| workspace.busy()) { return true; }
        self.worker.transaction_state().blocks_replacement() || self.pending.is_some()
    }
    pub(crate) fn has_pending_edits(&self) -> bool {
        !self.changes.is_empty() || self.cell_draft_changed() || self.inline_rename_changed()
    }
    pub(crate) fn discard_for_close(&mut self) {
        if !self.close_work_blocked() { self.discard_changes(); }
    }
    // The oldest editor is the connection's persistent scratchpad, even when
    // closed. Other tabs and the reopen stack are only retained in memory.
    fn scratchpad(&self) -> Option<&QueryTab> {
        self.tabs.iter().chain(&self.closed_tabs).min_by_key(|tab| tab.id)
    }
    pub(crate) fn recovery_documents(&self) -> Vec<QueryDocument> {
        let mut documents: Vec<_> = self.window_recovery.iter().map(QueryDocument::capture).collect();
        if let Some(tab) = self.scratchpad() {
            let mut document = QueryDocument::capture(tab);
            document.scope = self.draft_scope.clone().or(document.scope);
            document.closed = true;
            // A dormant placeholder must not replace a not-yet-opened draft.
            if document.recoverable() || !documents.iter().any(|saved| saved.scope == document.scope) {
                documents.insert(0, document);
            }
        }
        single_scratchpads(documents)
    }
    pub(crate) fn archive_window(&mut self, mut child: Self) {
        for document in child.recovery_documents() {
            self.window_recovery.retain(|tab| tab.draft_scope != document.scope);
            self.window_recovery.push(document.restore());
        }
        self.merge_window_preferences(&mut child);
    }
    pub(crate) fn publish_shared_preferences(&mut self) -> bool {
        if !std::mem::take(&mut self.shared_preferences_dirty) {
            return false;
        }
        self.shared_preferences_revision = self.shared_preferences_revision.wrapping_add(1);
        true
    }
    pub(crate) fn sync_window_preferences(&self, child: &mut Self) {
        if child.shared_preferences_revision == self.shared_preferences_revision {
            return;
        }
        child.prefs.appearance = self.prefs.appearance;
        child.prefs.touch_id = self.prefs.touch_id;
        child.prefs.favorites = self.prefs.favorites.clone();
        child.prefs.query_directory = self.prefs.query_directory.clone();
        child.prefs.history = self.prefs.history.clone();
        child.prefs.query_history = self.prefs.query_history.clone();
        child.prefs.column_widths = self.prefs.column_widths.clone();
        child.prefs.pane_sizes = self.prefs.pane_sizes;
        if child.prefs.redis_browser != self.prefs.redis_browser {
            child.prefs.redis_browser = self.prefs.redis_browser.clone();
            if let Some(workspace)=&mut child.redis_workspace {workspace.reset_preferences();}
        }
        child.prefs.activity_visible = self.prefs.activity_visible;
        child.prefs.page_size = self.prefs.page_size;
        child.prefs.result_share = self.prefs.result_share;
        child.shared_preferences_revision = self.shared_preferences_revision;
    }
    pub(crate) fn merge_window_preferences(&mut self, child: &mut Self) -> bool {
        if !std::mem::take(&mut child.shared_preferences_dirty) {
            return false;
        }
        // Child received the authoritative snapshot before rendering. Publish its
        // exact edits, including removals, instead of append-only union semantics.
        self.prefs.appearance = child.prefs.appearance;
        self.prefs.touch_id = child.prefs.touch_id;
        self.prefs.favorites = child.prefs.favorites.clone();
        self.prefs.query_directory = child.prefs.query_directory.clone();
        self.prefs.history = child.prefs.history.clone();
        self.prefs.query_history = child.prefs.query_history.clone();
        self.prefs.column_widths = child.prefs.column_widths.clone();
        self.prefs.pane_sizes = child.prefs.pane_sizes;
        if self.prefs.redis_browser != child.prefs.redis_browser {
            self.prefs.redis_browser = child.prefs.redis_browser.clone();
            if let Some(workspace)=&mut self.redis_workspace {workspace.reset_preferences();}
        }
        self.prefs.activity_visible = child.prefs.activity_visible;
        self.prefs.page_size = child.prefs.page_size;
        self.prefs.result_share = child.prefs.result_share;
        self.prefs.history.truncate(100);
        self.shared_preferences_revision = self.shared_preferences_revision.wrapping_add(1);
        child.shared_preferences_revision = self.shared_preferences_revision;
        true
    }
    pub(crate) fn new_window(
        &mut self,
        ctx: &egui::Context,
        request: crate::session_windows::WindowRequest,
    ) -> Self {
        let scope = request.draft_scope();
        let prefs = Preferences {
            appearance: self.prefs.appearance,
            touch_id: self.prefs.touch_id,
            favorites: self.prefs.favorites.clone(),
            query_directory: self.prefs.query_directory.clone(),
            history: self.prefs.history.clone(),
            query_history: self.prefs.query_history.clone(),
            connection_styles: self.prefs.connection_styles.clone(),
            activity_visible: self.prefs.activity_visible,
            column_widths: self.prefs.column_widths.clone(),
            pane_sizes: self.prefs.pane_sizes,
            redis_browser: self.prefs.redis_browser.clone(),
            page_size: self.prefs.page_size,
            result_share: self.prefs.result_share,
            connections_migrated: true,
            ..Default::default()
        };
        if let crate::session_windows::WindowConnection::Redis { settings, password, sentinel_password } = request.connection {
            let mut app = Self::with_optional_connection(ctx, prefs, None, None);
            app.active_profile = request.identity;
            app.child_window = true;
            app.connections = false;
            app.shared_preferences_revision = self.shared_preferences_revision;
            app.profiles_revision = self.profiles_revision;
            #[cfg(not(target_arch = "wasm32"))]
            { app.engine = "Redis".into(); app.label = request.title;
              app.redis_workspace = Some(crate::redis_workspace::Workspace::new_with_sentinel(*settings, password, sentinel_password, ctx.clone())); }
            #[cfg(target_arch = "wasm32")]
            { let _ = (settings, password, sentinel_password); app.error = Some("Redis connections require the desktop app.".into()); }
            return app;
        }
        let command = match request.connection {
            crate::session_windows::WindowConnection::Redis { .. } => unreachable!(),
            #[cfg(any(feature = "qa", test))]
            crate::session_windows::WindowConnection::Demo => Command::Open(None),
            crate::session_windows::WindowConnection::Sqlite(path) => Command::Open(Some(path)),
            crate::session_windows::WindowConnection::Mysql(config) => Command::OpenMysql(*config),
            crate::session_windows::WindowConnection::Postgres(config) => {
                Command::OpenPostgres(*config)
            }
        };
        let mut app = Self::with_initial_connection(ctx, prefs, command, request.identity);
        app.draft_scope = scope.clone();
        if scope.is_some() {
            let (matching, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.window_recovery)
                .into_iter().partition(|tab| tab.draft_scope == scope);
            app.window_recovery = matching;
            self.window_recovery = others;
        }
        if request.recover_sql && !self.window_recovery.is_empty() {
            app.tabs = std::mem::take(&mut self.window_recovery);
            for tab in &mut app.tabs {
                tab.open = true;
            }
            app.tab = 0;
            app.view = View::Query;
            app.show_recovered_on_connect = true;
        }
        app.child_window = true;
        app.shared_preferences_revision = self.shared_preferences_revision;
        app.profiles_revision = self.profiles_revision;
        // A queued request may predate a profile rename. Refresh only its identity.
        if let Some(Pending::ConnectProfile { identity, .. }) = &mut app.pending {
            Self::refresh_profile_identity_from(&self.prefs.saved_connections, identity);
        }
        app
    }
    pub(crate) fn save_with_window_documents(
        &mut self,
        storage: &mut dyn eframe::Storage,
        extra: Vec<QueryDocument>,
    ) {
        self.prefs.queries.clear();
        self.prefs.documents = self.scratchpad().map(QueryDocument::capture).into_iter().collect();
        self.prefs.closed_documents.clear();
        self.prefs.window_documents = single_scratchpads(
            extra.into_iter().chain(self.window_recovery.iter().map(QueryDocument::capture)).collect()
        );
        eframe::set_value(storage, "workspace", &self.prefs);
        self.prefs.documents.clear();
        self.prefs.closed_documents.clear();
        self.prefs.window_documents.clear();
    }

    fn supports_csv_import(&self) -> bool {
        matches!(self.engine.as_str(), "SQLite" | "PostgreSQL" | "MySQL" | "MariaDB")
    }

    fn supports_schema_changes(&self) -> bool {
        matches!(self.engine.as_str(), "SQLite" | "PostgreSQL" | "MySQL" | "MariaDB")
            && self
                .objects
                .iter()
                .any(|object| object.name == self.browse.table && object.kind == "table")
    }

    /// Row planners are distinct from schema rebuild/import capabilities.
    /// Engines whose query path enforces Safe mode in the database session.
    fn supports_safe_mode(&self) -> bool {
        matches!(self.engine.as_str(), "SQLite" | "PostgreSQL" | "MySQL" | "MariaDB")
    }

    fn safe_mode_active(&self) -> bool {
        self.safe && self.supports_safe_mode()
    }

    fn is_production(&self) -> bool {
        self.active_connection_style().environment.trim().eq_ignore_ascii_case("production")
    }

    fn supports_data_changes(&self) -> bool {
        self.engine == "SQLite"
            || (matches!(self.engine.as_str(), "PostgreSQL" | "MySQL" | "MariaDB")
                && !self.columns.is_empty())
    }

    /// Single, unpinned query results that reproduce one base table's rows can
    /// be edited like the Data view. Detection is catalog-only (no round trip).
    fn query_edit_target(&self) -> Option<&crate::result_edit::Target> {
        let tab = self.tabs.get(self.tab)?;
        (self.view == View::Query
            && !tab.grid.is_stored()
            && tab.selected_pin.is_none()
            && tab.results.len() == 1
            && tab.result_index == 0)
            .then_some(tab.edit_target.as_ref())
            .flatten()
    }

    /// Recognize a query result as editable using only the loaded catalog.
    fn update_query_edit_target(&mut self, index: usize) {
        let dialect = self
            .session_dialect
            .unwrap_or_else(|| crate::sql::Dialect::for_engine(&self.engine));
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let sql = tab.executed_sql.take();
        tab.edit_target = match (sql, tab.results.as_slice()) {
            (Some(sql), [grid]) if tab.result_error.is_none() && !grid.columns.is_empty() => {
                crate::result_edit::target(
                    &sql,
                    dialect,
                    &self.objects,
                    if matches!(dialect, crate::sql::Dialect::Postgres) {
                        grid.source.as_ref().map(|(schema, _)| schema.as_str())
                    } else { self.schemas.selected.as_deref() },
                    &grid.columns,
                )
                .filter(|target| match dialect {
                    crate::sql::Dialect::Sqlite => grid
                        .source
                        .as_ref()
                        .is_some_and(|(schema, table)| schema == "main" && table == &target.table),
                    crate::sql::Dialect::Postgres => {
                        grid.source.as_ref().is_some_and(|(schema, table)| {
                            self.objects.iter().any(|object| {
                                object.schema.as_ref() == Some(schema)
                                    && object.display_name() == table
                                    && object.name == target.table
                            })
                        })
                    }
                    _ => true,
                })
            }
            _ => None,
        };
    }

    /// Refresh only changed rows from the committed database state. Never
    /// re-execute the original SQL or replay writes after a read-back failure.
    fn apply_saved_rows_to_query_results(&mut self, saved: &[Change], refreshed: Option<&Result<Vec<db::RefreshedRow>, String>>) {
        for tab in &mut self.tabs {
            let Some(target) = &tab.edit_target else {
                continue;
            };
            if !saved.iter().any(|change| change.table() == target.table) {
                continue;
            }
            let Some(grid) = tab.results.first() else {
                continue;
            };
            let result = match refreshed {
                Some(Ok(rows)) => saved_query_rows(grid, &target.table, saved, rows),
                Some(Err(error)) => Err(error.clone()),
                None => Err("Saved-row refresh was unavailable".into()),
            };
            match result {
                Ok(Some(updated)) => {
                    let updated = Arc::new(updated);
                    if Arc::ptr_eq(&tab.grid, &tab.results[0]) { tab.result_search.cancel(); tab.result_pages = Default::default();
                        tab.grid = updated.clone(); }
                    tab.results[0] = updated;
                }
                Ok(None) => {}
                Err(error) => {
                    tab.results.clear();
                    if tab.selected_pin.is_none() { tab.result_search.cancel();
                        tab.result_pages = Default::default(); tab.grid = Arc::default(); }
                    tab.edit_target = None;
                    tab.result_error = Some(format!("Changes saved, but results could not be refreshed: {error}. Run the query again to reload the results."));
                }
            }
        }
        if self.view == View::Query {
            self.row_selection.clear();
            self.selected = None;
        }
    }

    /// Table that staged row edits in the visible grid belong to ("" if none).
    pub(super) fn edit_table(&self) -> &str {
        match self.view {
            View::Query => self.query_edit_target().map_or("", |target| target.table.as_str()),
            _ => &self.browse.table,
        }
    }

    /// Edit metadata positionally aligned with the visible grid's columns.
    pub(super) fn edit_columns(&self) -> &[Column] {
        match self.view {
            View::Query => self.query_edit_target().map_or(&[], |target| target.columns.as_slice()),
            _ => &self.columns,
        }
    }

    /// Staged changes shown over the visible grid, when it is an edit target.
    pub(super) fn staged_table(&self) -> Option<&str> {
        if (self.view == View::Query && self.tabs[self.tab].grid.fetching) || (self.view == View::Data && self.table.fetching) { return None; }
        Some(self.edit_table()).filter(|table| {
            !table.is_empty() && (self.view == View::Data || self.query_edit_target().is_some())
        })
    }

    pub(super) fn can_edit_rows(&self) -> bool {
        if self.safe || self.pending.is_some() {
            return false;
        }
        match self.view {
            View::Data => {
                self.supports_data_changes()
                    && self.columns.iter().any(|c| c.pk)
                    && self
                        .objects
                        .iter()
                        .any(|o| o.name == self.browse.table && o.kind == "table")
            }
            View::Query => {
                matches!(self.engine.as_str(), "SQLite" | "PostgreSQL" | "MySQL" | "MariaDB")
                    && self.query_edit_target().is_some_and(|target| !target.missing_key)
            }
            _ => false,
        }
    }

    /// Tables are created and renamed through staged changes, which need Safe mode off like every structure edit.
    fn can_stage_tables(&self) -> bool {
        self.supports_table_export() && !self.safe
    }

    /// The catalog key a new table is staged under: PostgreSQL keys carry the selected schema.
    fn new_table_key(&self, name: &str) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() { return Err("Enter a table name.".into()); }
        if self.engine == "PostgreSQL" {
            let schema = self.schemas.selected.as_deref().ok_or("Choose a schema first.")?;
            return Ok(format!("\"{}\".\"{}\"", schema.replace('"', "\"\""), name.replace('"', "\"\"")));
        }
        Ok(name.to_owned())
    }

    fn new_table_sql_name(&self, name: &str) -> String {
        let name = name.trim();
        match self.new_table_key(name) {
            Ok(key) if self.engine == "PostgreSQL" => key,
            _ if matches!(self.engine.as_str(), "MySQL" | "MariaDB") => format!("`{}`", name.replace('`', "``")),
            _ => format!("\"{}\"", name.replace('"', "\"\"")),
        }
    }

    fn stage_new_table(&mut self, draft: &NewTableDraft) -> Result<(), String> {
        let key = self.new_table_key(&draft.name)?;
        let taken = self.objects.iter().any(|o| o.name.eq_ignore_ascii_case(&key))
            || self.changes.iter().any(|c| matches!(c, Change::CreateTable { table, .. } if table.eq_ignore_ascii_case(&key)));
        if taken { return Err(format!("A table named {} already exists.", draft.name.trim())); }
        if self.changes.iter().any(|c| !c.is_table_change()) {
            return Err("Apply or discard the other staged changes first: tables are created and renamed on their own.".into());
        }
        let change = draft.change(key)?;
        self.changes.push(change);
        self.record_changes();
        self.review = None;
        Ok(())
    }

    /// Stages a foreign key on the open table after checking everything the UI can know;
    /// the driver validates again against the live schema when the SQL is planned.
    fn stage_foreign_key(&mut self, draft: &ForeignKeyDraft) -> Result<(), String> {
        if self.engine == "SQLite" { return Err("Foreign key changes are not supported for SQLite yet.".into()); }
        if self.changes.iter().any(Change::is_table_change) {
            return Err("A table is being created or renamed. Apply or discard that change before adding foreign keys.".into());
        }
        let table = self.browse.table.clone();
        let name = draft.name.trim();
        if name.is_empty() { return Err("Enter a constraint name.".into()); }
        if self.foreign_keys.iter().any(|key| key.name.eq_ignore_ascii_case(name) && self.foreign_key_drop_staged(&key.name)) {
            return Err(format!("The foreign key {name} is being removed. Undo that removal or choose another name."));
        }
        let taken = self.foreign_keys.iter().any(|key| key.name.eq_ignore_ascii_case(name))
            || self.changes.iter().any(|c| matches!(c, Change::AddForeignKey { table: t, name: n, .. } if t == &table && n.eq_ignore_ascii_case(name)));
        if taken { return Err(format!("A foreign key named {name} already exists.")); }
        if !self.objects.iter().any(|o| o.name == draft.ref_table && o.kind == "table") { return Err("Choose the referenced table.".into()); }
        let mut columns: Vec<String> = Vec::new();
        let mut ref_columns = Vec::new();
        for (local, referenced) in &draft.pairs {
            if !self.columns.iter().any(|c| &c.name == local) || self.column_drop_staged(local) { return Err(format!("Column {local} is not available.")); }
            if columns.contains(local) { return Err(format!("Column {local} is used twice.")); }
            if referenced.trim().is_empty() { return Err("Enter the referenced column for every pair.".into()); }
            columns.push(local.clone());
            ref_columns.push(referenced.trim().to_owned());
        }
        let action = |index: usize| db::FOREIGN_KEY_ACTIONS.get(index).copied().unwrap_or("NO ACTION");
        db::validate_foreign_key(&columns, &ref_columns, action(draft.on_delete), action(draft.on_update))?;
        self.changes.push(Change::AddForeignKey { table, name: name.to_owned(), columns, ref_table: draft.ref_table.clone(), ref_columns,
            on_delete: action(draft.on_delete).into(), on_update: action(draft.on_update).into() });
        self.record_changes();
        self.review = None;
        Ok(())
    }

    fn foreign_key_drop_staged(&self, name: &str) -> bool {
        self.changes.iter().any(|c| matches!(c, Change::DropForeignKey { table, name: n } if table == &self.browse.table && n == name))
    }

    /// Opens the Modify table dialog for `table`; it appears once that table is the open one.
    fn open_modify_table(&mut self, table: String) {
        if self.pending.is_some() && self.browse.table != table { return; }
        let baseline = self.changes.clone();
        if self.browse.table != table { self.open_table(table.clone()); }
        let history_position = self.history_position();
        self.modify_table = Some(ModifyTable { table, tab: ModifyTab::Columns, baseline, history_position, foreign_key: None });
    }

    /// Puts this table's changes back to what they were on opening, leaving every other table's untouched.
    fn cancel_modify_table(&mut self, modify: ModifyTable) {
        let other = |changes: &[Change]| changes.iter().filter(|c| c.table() != modify.table).cloned().collect::<Vec<_>>();
        let untouched = other(&self.changes) == other(&modify.baseline);
        if untouched {
            self.changes = modify.baseline.clone();
        } else {
            let mut restored = other(&self.changes);
            restored.extend(modify.baseline.iter().filter(|c| c.table() == modify.table).cloned());
            self.changes = restored;
        }
        // Nothing else changed: forget the cancelled steps so Undo cannot bring them back.
        if untouched { self.rewind_change_history(modify.history_position); } else { self.record_changes(); }
        self.review = None;
        self.changes_preview = None;
        self.changes_preview_error = None;
    }

    fn stage_foreign_key_drop(&mut self, name: &str) {
        if self.engine == "SQLite" || self.changes.iter().any(Change::is_table_change) || self.foreign_key_drop_staged(name) { return; }
        self.changes.push(Change::DropForeignKey { table: self.browse.table.clone(), name: name.to_owned() });
        self.record_changes();
        self.review = None;
    }

    /// Unstages the given change positions (highest first so the rest stay valid).
    fn unstage(&mut self, positions: &[usize]) {
        for index in positions.iter().rev() { self.changes.remove(*index); }
        self.record_changes();
        self.review = None;
    }

    fn modify_table_dialog(&mut self, ctx: &egui::Context, mut modify: ModifyTable) {
        let mut open = true;
        let (mut stage, mut cancel) = (false, false);
        let busy = self.add_column.is_some() || self.alter_column.is_some() || self.index_draft.is_some() || self.rename.is_some();
        let editable = self.supports_schema_changes() && !self.safe && self.pending.is_none() && !busy;
        let blocked = self.changes.iter().any(Change::is_table_change);
        let table = self.browse.table.clone();
        let current = self.table_structure_changes();
        // The page behind is inert while editing: a screen-sized layer below every window swallows pointer input.
        egui::Area::new(egui::Id::new((ctx.viewport_id(), "modify-table-blocker"))).order(egui::Order::Background)
            .fixed_pos(ctx.content_rect().min).sense(egui::Sense::click_and_drag())
            .show(ctx, |ui| { ui.allocate_rect(ctx.content_rect(), egui::Sense::click_and_drag()); });
        schema_dialog_sized(ctx, "Modify table", "Modify table", MODIFY_DIALOG_WIDTH).open(&mut open).show(ctx, |ui| {
            ui.label(RichText::new(format!("Table {}", plain_table_name(&table))).weak());
            if self.safe { ui.colored_label(ui.visuals().error_fg_color, "Turn off Safe mode to change the structure."); }
            if blocked { ui.colored_label(ui.visuals().error_fg_color, "A table is being created or renamed. Apply or discard that change first."); }
            let editable = editable && !blocked;
            ui.horizontal(|ui| {
                for (tab, label) in [(ModifyTab::Columns, "Columns"), (ModifyTab::Indexes, "Indexes"), (ModifyTab::ForeignKeys, "Foreign keys")] {
                    ui.selectable_value(&mut modify.tab, tab, label);
                }
            });
            ui.separator();
            let green = Color32::from_rgb(70, 170, 90);
            match modify.tab {
                ModifyTab::Columns => self.modify_columns_tab(ui, editable, green),
                ModifyTab::Indexes => self.modify_indexes_tab(ui, editable, green),
                ModifyTab::ForeignKeys => self.modify_foreign_keys_tab(ui, editable, green, &mut modify.foreign_key),
            }
            ui.add_space(6.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.strong("SQL preview");
                if ui.add_enabled(self.pending.is_none() && !current.is_empty(), egui::Button::new("Refresh preview"))
                    .on_hover_text("Show the SQL for this table's staged changes without applying anything").clicked() {
                    self.changes_preview_error = None;
                    self.dispatch(Command::Plan(current.clone()), Pending::PlanPreview(current.clone()));
                }
                ui.weak("Staged changes of this table; nothing runs until you review and apply.");
            });
            self.show_changes_preview(ui, &current, "modify-sql-preview", 140.0, false);
            let (cancelled, staged) = schema_dialog_footer(ui, "Done", true);
            cancel = cancelled;
            stage = staged;
        });
        if stage { return; }
        if cancel || !open { self.cancel_modify_table(modify); } else { self.modify_table = Some(modify); }
    }

    fn modify_columns_tab(&mut self, ui: &mut egui::Ui, editable: bool, green: Color32) {
        let columns: Vec<(String, String, bool)> = self.columns.iter().map(|c| (c.name.clone(), c.data_type.clone(), c.pk)).collect();
        let table = self.browse.table.clone();
        let adds: Vec<(usize, db::ColumnDefinition)> = self.changes.iter().enumerate().filter_map(|(i, c)| match c {
            Change::AddColumn { table: t, definition } if t == &table => Some((i, definition.clone())),
            _ => None,
        }).collect();
        let sqlite = self.engine == "SQLite";
        if ui.add_enabled(editable, egui::Button::new("+ Column")).clicked() {
            self.add_column = Some(ColumnDraft { table: table.clone(), name: String::new(), data_type: "TEXT".into(), not_null: false,
                default_kind: 0, default_text: String::new(), error: None });
        }
        let row_height = ui.spacing().interact_size.y + 4.0;
        egui::ScrollArea::vertical().id_salt("modify-columns").max_height(220.0).auto_shrink([false, true])
            .show_rows(ui, row_height, columns.len() + adds.len(), |ui, range| {
                for row in range {
                    let Some((name, data_type, pk)) = columns.get(row) else {
                        let Some((position, definition)) = adds.get(row - columns.len()) else { continue };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("+ {}", definition.name)).color(green));
                            ui.weak(&definition.data_type);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.add_enabled(editable, egui::Button::new("Remove")).on_hover_text("Unstage this column").clicked() { self.unstage(&[*position]); }
                            });
                        });
                        continue;
                    };
                    let dropped = self.column_drop_staged(name);
                    ui.horizontal(|ui| {
                        if dropped { ui.label(RichText::new(name.as_str()).strikethrough().weak()); } else { ui.label(name.as_str()); }
                        ui.weak(data_type.as_str());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if dropped {
                                if ui.add_enabled(editable, egui::Button::new("Undo")).clicked() {
                                    let positions: Vec<usize> = self.changes.iter().enumerate().filter(|(_, c)| matches!(c, Change::DropColumn { table: t, column } if t == &table && column == name)).map(|(i, _)| i).collect();
                                    self.unstage(&positions);
                                }
                                return;
                            }
                            let removable = editable && !sqlite && !*pk;
                            if ui.add_enabled(removable, egui::Button::new("Remove")).on_disabled_hover_text(if *pk { "Primary key columns cannot be dropped here. Use SQL." } else { "Dropping columns is not supported for SQLite yet" }).clicked() {
                                self.changes.retain(|c| !matches!(c, Change::RenameColumn { table: t, from, .. } if t == &table && from == name)
                                    && !matches!(c, Change::AlterColumn { table: t, column, .. } if t == &table && column == name));
                                self.changes.push(Change::DropColumn { table: table.clone(), column: name.clone() });
                                self.record_changes();
                                self.review = None;
                            }
                            if ui.add_enabled(editable, egui::Button::new("Rename…")).clicked() {
                                self.rename_inline = false;
                                self.rename = Some((name.clone(), name.clone()));
                            }
                            if ui.add_enabled(editable, egui::Button::new("Edit…")).clicked() { self.alter_column = alter_draft(&self.browse.table, &self.columns, &self.changes, name); }
                        });
                    });
                }
            });
    }

    fn modify_indexes_tab(&mut self, ui: &mut egui::Ui, editable: bool, green: Color32) {
        let table = self.browse.table.clone();
        if ui.add_enabled(editable && !self.columns.is_empty(), egui::Button::new("+ Index")).clicked() {
            let first = self.columns[0].name.clone();
            self.index_draft = Some(IndexDraft { table: table.clone(), name: format!("{}_{}_idx", self.current_table_name(), first),
                available_columns: self.columns.iter().map(|c| c.name.clone()).collect(), keys: vec![(first, false)], unique: false, replaces: None });
        }
        // Staged state per real index, as in the Index view: an edit is DropIndex + CreateIndex.
        let mut states: std::collections::HashMap<String, (Vec<usize>, bool)> = Default::default();
        let mut added: Vec<(Vec<usize>, String)> = Vec::new();
        for group in self.structure_change_groups() {
            match group.iter().map(|i| &self.changes[*i]).collect::<Vec<_>>()[..] {
                [Change::DropIndex { name, .. }, Change::CreateIndex { .. }] => { states.insert(name.clone(), (group.clone(), true)); }
                [Change::DropIndex { name, .. }] => { states.insert(name.clone(), (group.clone(), false)); }
                [Change::CreateIndex { name, columns, .. }] => added.push((group.clone(), format!("+ {name}  ({})", columns.iter().map(|(c, _)| c.as_str()).collect::<Vec<_>>().join(", ")))),
                _ => {}
            }
        }
        let indexes: Vec<(String, String, String)> = self.indexes.iter().map(|i| (i.name.clone(), i.columns.join(", "), i.origin.clone())).collect();
        egui::ScrollArea::vertical().id_salt("modify-indexes").max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
            if indexes.is_empty() && added.is_empty() { ui.weak("This table has no indexes."); }
            for (name, columns, origin) in &indexes {
                let state = states.get(name);
                ui.horizontal(|ui| {
                    match state {
                        Some((_, false)) => { ui.label(RichText::new(name.as_str()).strikethrough().weak()); }
                        Some((_, true)) => { ui.label(RichText::new(format!("{name} (edited)")).color(green)); }
                        None => { ui.label(name.as_str()); }
                    }
                    ui.weak(format!("({columns})"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some((positions, _)) = state {
                            if ui.add_enabled(editable, egui::Button::new("Undo")).clicked() { self.unstage(positions); }
                        } else if ui.add_enabled(editable && matches!(origin.as_str(), "c" | "k"), egui::Button::new("Remove"))
                            .on_disabled_hover_text("Constraint-backed indexes are changed with SQL.").clicked() {
                            self.changes.push(Change::DropIndex { table: table.clone(), name: name.clone() });
                            self.record_changes();
                            self.review = None;
                        }
                    });
                });
            }
            for (positions, text) in &added {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(text.as_str()).color(green));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(editable, egui::Button::new("Remove")).on_hover_text("Unstage this index").clicked() { self.unstage(positions); }
                    });
                });
            }
        });
    }

    fn modify_foreign_keys_tab(&mut self, ui: &mut egui::Ui, editable: bool, green: Color32, draft: &mut Option<ForeignKeyDraft>) {
        let table = self.browse.table.clone();
        let sqlite = self.engine == "SQLite";
        let editable = editable && !sqlite;
        if sqlite { ui.weak("Foreign key changes are not supported for SQLite yet."); }
        if draft.is_none() && ui.add_enabled(editable && !self.columns.is_empty(), egui::Button::new("+ Foreign key")).clicked() {
            let first = self.columns[0].name.clone();
            *draft = Some(ForeignKeyDraft { name: format!("fk_{}_{}", self.current_table_name(), first), ref_table: String::new(),
                pairs: vec![(first, String::new())], on_delete: 3, on_update: 3, error: None });
        }
        let mut stage = false;
        let mut close = false;
        if let Some(form) = draft {
            egui::Frame::new().fill(ui.visuals().faint_bg_color).corner_radius(6).inner_margin(8).show(ui, |ui| {
                egui::Grid::new("modify-fk-fields").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut form.name).desired_width(240.0));
                    ui.end_row();
                    ui.label("Referenced table");
                    let shown = self.objects.iter().find(|o| o.name == form.ref_table).map(|o| o.display_name().to_owned()).unwrap_or_else(|| "Choose a table".into());
                    egui::ComboBox::from_id_salt("modify-fk-table").selected_text(shown).width(240.0).show_ui(ui, |ui| {
                        for object in self.objects.iter().filter(|o| o.kind == "table") {
                            ui.selectable_value(&mut form.ref_table, object.name.clone(), object.display_name());
                        }
                    });
                    ui.end_row();
                    ui.label("Columns");
                    ui.vertical(|ui| {
                        let mut remove = None;
                        for (i, (local, referenced)) in form.pairs.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                egui::ComboBox::from_id_salt(("modify-fk-local", i)).selected_text(local.as_str()).width(150.0).show_ui(ui, |ui| {
                                    for column in &self.columns { ui.selectable_value(local, column.name.clone(), &column.name); }
                                });
                                ui.label("→");
                                ui.add(egui::TextEdit::singleline(referenced).hint_text("referenced column").desired_width(160.0));
                                if ui.add_enabled(i > 0, egui::Button::new("×")).on_hover_text("Remove this column pair").clicked() { remove = Some(i); }
                            });
                        }
                        if let Some(i) = remove { form.pairs.remove(i); }
                        if form.pairs.len() < self.columns.len().min(16) && ui.button("+ Column pair").clicked() {
                            let next = self.columns.iter().find(|c| !form.pairs.iter().any(|(l, _)| l == &c.name)).map(|c| c.name.clone());
                            if let Some(next) = next { form.pairs.push((next, String::new())); }
                        }
                    });
                    ui.end_row();
                    for (label, value, salt) in [("On delete", &mut form.on_delete, "modify-fk-delete"), ("On update", &mut form.on_update, "modify-fk-update")] {
                        ui.label(label);
                        egui::ComboBox::from_id_salt(salt).selected_text(db::FOREIGN_KEY_ACTIONS[*value]).width(150.0).show_ui(ui, |ui| {
                            for (i, action) in db::FOREIGN_KEY_ACTIONS.iter().enumerate() { ui.selectable_value(value, i, *action); }
                        });
                        ui.end_row();
                    }
                });
                if let Some(error) = &form.error { ui.colored_label(ui.visuals().error_fg_color, error); }
                ui.horizontal(|ui| {
                    stage = ui.add_enabled(editable, crate::controls::primary_button(ui, "Add foreign key")).clicked();
                    close = ui.button("Cancel").clicked();
                });
            });
        }
        if stage && let Some(form) = draft.take() {
            match self.stage_foreign_key(&form) {
                Ok(()) => {}
                Err(error) => { *draft = Some(ForeignKeyDraft { error: Some(error), ..form }); }
            }
        } else if close {
            *draft = None;
        }
        // Current keys, the staged drops among them, then staged additions.
        let keys: Vec<(String, String)> = self.foreign_keys.iter().map(|key| (key.name.clone(),
            format!("({}) → {}({})", key.columns.join(", "), key.table, key.referenced_columns.join(", ")))).collect();
        let staged: Vec<(String, Vec<usize>)> = self.changes.iter().enumerate().filter_map(|(i, c)| match c {
            Change::AddForeignKey { table: t, .. } if t == &table => describe_change(c).map(|text| (text, vec![i])),
            _ => None,
        }).collect();
        egui::ScrollArea::vertical().id_salt("modify-fks").max_height(180.0).auto_shrink([false, true]).show(ui, |ui| {
            if keys.is_empty() && staged.is_empty() { ui.weak("This table has no foreign keys."); }
            for (name, detail) in &keys {
                let dropped = self.foreign_key_drop_staged(name);
                ui.horizontal(|ui| {
                    if dropped { ui.label(RichText::new(name.as_str()).strikethrough().weak()); } else { ui.label(name.as_str()); }
                    ui.weak(detail.as_str());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if dropped {
                            if ui.add_enabled(editable, egui::Button::new("Undo")).clicked() {
                                let positions: Vec<usize> = self.changes.iter().enumerate().filter(|(_, c)| matches!(c, Change::DropForeignKey { table: t, name: n } if t == &table && n == name)).map(|(i, _)| i).collect();
                                self.unstage(&positions);
                            }
                        } else if ui.add_enabled(editable, egui::Button::new("Remove")).clicked() {
                            self.stage_foreign_key_drop(name);
                        }
                    });
                });
            }
            for (text, positions) in &staged {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("+ {}", text.trim_start_matches("Add foreign key "))).color(green));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(editable, egui::Button::new("Remove")).on_hover_text("Unstage this foreign key").clicked() { self.unstage(positions); }
                    });
                });
            }
        });
    }

    /// The stored SQL preview (or its error) when it was planned for exactly `current`.
    fn show_changes_preview(&self, ui: &mut egui::Ui, current: &[Change], id: &str, max_height: f32, heading: bool) {
        if let Some((_, error)) = self.changes_preview_error.as_ref().filter(|(changes, _)| changes == current) {
            ui.add_space(4.0);
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some((_, sql)) = self.changes_preview.as_ref().filter(|(changes, _)| changes == current) {
            let text = sql.join("\n\n");
            ui.horizontal(|ui| {
                if heading { ui.strong("SQL preview"); }
                if clipboard_button(ui).clicked() { ui.ctx().copy_text(text.clone()); }
            });
            egui::ScrollArea::both().id_salt(id).max_height(max_height).auto_shrink([false, true]).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(text.as_str()).monospace()).wrap_mode(egui::TextWrapMode::Extend).selectable(true));
            });
        }
    }

    fn stage_table_rename(&mut self, draft: &RenameTableDraft) -> Result<(), String> {
        let to = draft.to.trim();
        if self.objects.iter().any(|o| o.name != draft.table && o.display_name().eq_ignore_ascii_case(to)) {
            return Err(format!("A table or view named {to} already exists."));
        }
        if self.changes.iter().any(|c| !c.is_table_change()) {
            return Err("Apply or discard the other staged changes first: tables are created and renamed on their own.".into());
        }
        let change = Change::RenameTable { table: draft.table.clone(), to: to.to_owned() };
        db::validate_table_changes(std::slice::from_ref(&change))?;
        self.changes.retain(|c| !matches!(c, Change::RenameTable { table, .. } if table == &draft.table));
        self.changes.push(change);
        self.record_changes();
        self.review = None;
        Ok(())
    }

    fn supports_table_export(&self) -> bool {
        matches!(self.engine.as_str(), "SQLite" | "PostgreSQL" | "MySQL" | "MariaDB")
    }

    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        crate::fonts::install(&cc.egui_ctx);
        let prefs: Preferences = cc
            .storage
            .and_then(|s| eframe::get_value(s, "workspace"))
            .unwrap_or_default();
        Self::with_launcher_preferences(&cc.egui_ctx, prefs)
    }

    /// Host the real workspace directly on the disposable sample database.
    /// Demo sessions deliberately ignore saved connections and recovered drafts.
    pub fn new_demo(cc: &eframe::CreationContext<'_>) -> Self {
        crate::fonts::install(&cc.egui_ctx);
        Self::with_initial_connection(
            &cc.egui_ctx,
            Preferences::default(),
            Command::Open(None),
            None,
        )
    }

    /// Open the disposable Redis workspace directly in the browser demo.
    #[cfg(target_arch = "wasm32")]
    pub fn new_redis_demo(cc: &eframe::CreationContext<'_>) -> Self {
        let mut app = Self::new_demo(cc);
        app.redis_workspace = Some(crate::redis_workspace::Workspace::new(
            Default::default(), String::new(), cc.egui_ctx.clone(),
        ));
        app.redis_demo_active = true;
        app.connections = false;
        app
    }

    #[cfg(test)]
    fn with_preferences(ctx: &egui::Context, prefs: Preferences) -> Self {
        Self::with_initial_connection(ctx, prefs, Command::Open(None), None)
    }

    fn with_launcher_preferences(ctx: &egui::Context, prefs: Preferences) -> Self {
        let mut app = Self::with_optional_connection(ctx, prefs, None, None);
        for mut tab in app.tabs.drain(..).chain(app.closed_tabs.drain(..)) {
            if !tab.sql.trim().is_empty() || tab.source_path.is_some() {
                tab.open = false;
                app.window_recovery.push(tab);
            }
        }
        app.tabs.push(QueryTab::dormant());
        app.connections = true;
        app.label = "Not connected".into();
        app
    }

    fn with_initial_connection(
        ctx: &egui::Context,
        prefs: Preferences,
        initial: Command,
        identity: Option<ProfileIdentity>,
    ) -> Self {
        Self::with_optional_connection(ctx, prefs, Some(initial), identity)
    }

    fn with_optional_connection(
        ctx: &egui::Context,
        mut prefs: Preferences,
        initial: Option<Command>,
        identity: Option<ProfileIdentity>,
    ) -> Self {
        crate::context_click::install(ctx);
        prefs.documents.truncate(1);
        if prefs.documents.is_empty() {
            prefs.documents = std::mem::take(&mut prefs.closed_documents).into_iter().take(1).collect();
        }
        prefs.closed_documents.clear();
        prefs.queries.truncate(1);
        prefs.window_documents = single_scratchpads(std::mem::take(&mut prefs.window_documents));
        connections::migrate_recent(&mut prefs);
        if prefs.query_history.is_empty() {
            prefs.query_history = prefs.history.iter().map(|sql| query_history::Entry { sql: sql.clone(), timestamp: None }).collect();
        }
        apply_theme(ctx, prefs.appearance);
        let tabs = if !prefs.documents.is_empty() {
            std::mem::take(&mut prefs.documents)
                .into_iter()
                .map(QueryDocument::restore)
                .collect()
        } else if prefs.queries.is_empty() {
            vec![QueryTab::dormant()]
        } else {
            std::mem::take(&mut prefs.queries)
                .into_iter()
                .map(QueryTab::new)
                .collect()
        };
        let closed_tabs = std::mem::take(&mut prefs.closed_documents)
            .into_iter()
            .map(QueryDocument::restore)
            .collect();
        let window_recovery = std::mem::take(&mut prefs.window_documents)
            .into_iter()
            .filter(QueryDocument::recoverable)
            .map(QueryDocument::restore)
            .collect();
        prefs.queries.clear();
        let worker = Worker::new(ctx.clone());
        let (files_tx, files_rx) = mpsc::channel();
        let mut app = Self {
            #[cfg(unix)]
            matrix: None,
            child_window: false,
            draft_scope: None,
            recover_next_window: false,
            show_recovered_on_connect: false,
            shared_preferences_revision: 0,
            shared_preferences_dirty: false,
            manager_requested: false,
            window_requests: Vec::new(),
            worker,
            prefs,
            pending: None,
            started: Instant::now(),
            label: "Connecting…".into(),
            engine: String::new(),
            session_dialect: None,
            schemas: db::SchemaCatalog::default(),
            connected_database: None,
            table_display_name: None,
            connection_manager: Default::default(),
            #[cfg(target_arch = "wasm32")]
            redis_demo_active: false,
            redis_workspace: None,
            language: Default::default(),
            active_profile: None,
            profiles_revision: 0,
            objects: vec![],
            browse: Browse::default(),
            columns: vec![],
            details_loaded: true,
            details_requested: false,
            indexes: vec![],
            triggers: vec![],
            foreign_keys: vec![],
            table_tabs: vec![],
            active_table_tab: None,
            next_table_tab_id: 0,
            selected_index: None,
            selected_indexes: Default::default(),
            table: Arc::default(),
            table_loaded: false,
            tabs,
            closed_tabs,
            window_recovery,
            tab: 0,
            view: View::Data,
            search: String::new(),
            filter: String::new(),
            filters_visible: false,
            focus_filter: false,
            focus_page_grid: false,
            filter_column: String::new(),
            filter_rules: Vec::new(),
            filter_rules_table: String::new(),
            filter_rules_original: Vec::new(),
            paste_requested: false,
            safe: false,
            protection: Default::default(),
            settings_open: false,
            destructive_confirm: None,
            close_table_confirmation: None,
            navigation_confirmation: None,
            skip_destructive_confirm: false,
            status: "Ready".into(),
            error: None,
            selected: None,
            row_selection: Default::default(),
            saved_selection: None,
            selected_column: None,
            selected_columns: Default::default(),
            structure_search: String::new(),
            structure_search_seen: String::new(),
            field_search: String::new(),
            csv_preview: None,
            csv_mapping: csv_mapping::Mapping::default(),
            csv_empty_as_null: false,
            csv_postgres_inserts: false,
            csv_review: None,
            sidebar_selection: Default::default(),
            sidebar_expanded: Default::default(),
            sidebar_cursor: None,
            sidebar_keys: false,
            sidebar_keys_ctx: None,
            sidebar_scroll_to: None,
            sidebar_export: None,
            result_share: None,
            sidebar_export_epoch: 0,
            inspector: true,
            history: false,
            query_library: Default::default(),
            #[cfg(target_arch = "wasm32")]
            browser_export: Default::default(),
            navigator: navigator::Navigator::new(initial.as_ref()),
            query_monitor: Default::default(),
            ddl_preview: None,
            json_editor: None,
            date_picker: None,
            activity: Default::default(),
            last_operation_ms: None,
            query_completion: None,
            sidebar_section: 0,
            compact_panel: 0,
            history_search: String::new(),
            history_selected: None,
            connections: false,
            edit: None,
            changes: Vec::new(),
            change_history: change_history::ChangeHistory::default(),
            review: None,
            review_sql: Vec::new(),
            changes_preview: None,
            changes_preview_error: None,
            rename: None,
            rename_inline: false,
            rename_focus: false,
            add_column: None,
            alter_column: None,
            index_draft: None,
            new_table: None,
            table_rename: None,
            modify_table: None,
            files_tx,
            files_rx,
            frame_ms: 0.0,
        };
        let pending = identity.map_or(Pending::Connect(None), |identity| Pending::ConnectProfile {
            recent: None,
            identity,
        });
        if let Some(initial) = initial {
            app.dispatch(initial, pending);
        }
        app
    }

    fn receive_plan(&mut self, plan: ChangePlan, pending: Option<Pending>) {
        let dialect = crate::sql::Dialect::for_engine(&self.engine);
        let sql: Vec<String> = plan.statements.iter()
            .map(|s| crate::review_sql::readable_dialect(&s.sql, &s.parameters, dialect))
            .collect();
        if let Some(Pending::PlanPreview(changes)) = pending {
            self.changes_preview = Some((changes, sql));
            return;
        }
        self.review_sql = sql;
        self.review = Some(plan);
        self.status = "Changes prepared".into();
        self.submit_changes(matches!(pending, Some(Pending::Plan(false))));
    }

    fn dispatch(&mut self, command: Command, pending: Pending) {
        if self.pending.is_some() { return; }
        let Some((command, pending)) = self.protect_command(command, pending) else { return; };
        self.dispatch_authorized(command, pending);
    }

    fn dispatch_authorized(&mut self, command: Command, pending: Pending) {
        if self.pending.is_some() {
            return;
        }
        if command.replaces_connection() {
            if self.worker.transaction_state().blocks_replacement() {
                self.error = Some("Finish SQL transactions with COMMIT or ROLLBACK before switching connections.".into());
                return;
            }
            if self.has_pending_edits() {
                if self.navigation_confirmation.is_none() {
                    self.navigation_confirmation = Some(NavigationConfirmation::connection(command, pending));
                    self.error = None;
                }
                return;
            }
            self.clear_untouched_editors();
        }
        #[cfg(target_arch = "wasm32")]
        if matches!(command, Command::Open(None)) { self.worker.restart_if_failed(); }
        if command.replaces_connection() || matches!(command, Command::SelectSchema(_)) {
            #[cfg(unix)]
            self.pause_matrix(true);
            self.sidebar_selection = Default::default();
            self.sidebar_export = None;
            self.sidebar_export_epoch = self.sidebar_export_epoch.wrapping_add(1);
        }
        let history_sql = match &command { Command::Query { sql, .. } => Some(sql.clone()), _ => None };
        let description = activity_description(&command, crate::sql::Dialect::for_engine(&self.engine));
        self.protection.connecting(&command);
        match self.worker.send(command) {
            Ok(()) => {
                if let Some(sql) = description { self.log_activity(sql); }
                if let Some(sql) = history_sql {
                    self.prefs.history.retain(|entry| entry != &sql);
                    self.prefs.history.insert(0, sql.clone());
                    self.prefs.history.truncate(100);
                    self.shared_preferences_dirty = true;
                    self.record_query_history(sql);
                }
                if matches!(pending, Pending::Query(_)) { crate::query_notification::prepare(); }
                self.pending = Some(pending);
                self.started = Instant::now();
                self.error = None;
                self.status = "Working…".into();
            }
            Err(e) => { self.protection.connection_failed(); self.error = Some(e); },
        }
    }

    pub(crate) fn poll_with_notifications(&mut self, ctx: &egui::Context) {
        self.poll();
        if let Some(outcome) = crate::query_notification::take_background_completion(
            &mut self.query_completion, ctx.input(|input| input.focused),
        ) {
            crate::query_notification::show(ctx, outcome);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn apply_progressive(&mut self, grid: Arc<Grid>) {
        match self.pending {
            Some(Pending::Query(index)) => {
                let tab = &mut self.tabs[index];
                if tab.grid.stream_id != grid.stream_id {
                    tab.result_search.cancel();
                    tab.result_pages = Default::default();
                    tab.selected_pin = None;
                    tab.edit_target = None;
                    tab.result_error = None;
                    tab.results.clear();
                    tab.result_index = 0;
                    tab.result_view = ResultView::Data;
                    if self.view == View::Query && self.tab == index {
                        self.selected = None;
                        self.row_selection.clear();
                    }
                }
                tab.result_pages.promote(&mut tab.grid, &grid);
                tab.grid = grid;
            }
            Some(Pending::Table) => {
                if self.table.stream_id != grid.stream_id {
                    self.columns.clear();
                    self.foreign_keys.clear();
                    self.selected = None;
                    self.row_selection.clear();
                }
                self.table = grid;
            }
            _ => {}
        }
    }

    pub(crate) fn poll(&mut self) {
        self.poll_query_groups();
        #[cfg(target_arch = "wasm32")]
        self.worker.check_health();
        #[cfg(target_arch = "wasm32")]
        if self.browser_export.borrow().as_ref().is_some_and(|worker| worker.expired()) {
            self.browser_export.borrow_mut().take();
            self.error = Some("Export timed out. No download was created.".into());
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(error) = self.worker.take_notice() { self.error = Some(error); }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(grid) = self.worker.take_progressive() {
            self.apply_progressive(grid);
        }
        loop {
            let result = match self.worker.rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) if self.pending.is_some() =>
                    Err("Database worker disconnected. The operation's outcome is unknown; reconnect and verify before retrying writes.".into()),
                Err(mpsc::TryRecvError::Disconnected) => break,
            };
            let elapsed = self.started.elapsed().as_secs_f64() * 1000.0;
            self.last_operation_ms = Some(elapsed);
            match &result {
                Ok(Payload::Table { grid, .. }) => {
                    self.last_operation_ms = Some(grid.elapsed.as_secs_f64() * 1000.0)
                }
                Ok(Payload::Query { report, .. }) => {
                    self.last_operation_ms = Some(report.elapsed.as_secs_f64() * 1000.0)
                }
                _ => {}
            }
            if let Ok(Payload::Table {
                sql, parameters, ..
            }) = &result
            {
                let statement = bounded_log_text(&crate::review_sql::readable_dialect(sql, parameters, crate::sql::Dialect::for_engine(&self.engine)));
                // Generated browsing SQL belongs in Activity, not user query history.
                self.log_activity(statement);
            }
            let pending = self.pending.take();
            if matches!(pending, Some(Pending::Query(_))) {
                self.query_completion = match &result {
                    Ok(Payload::Query { report, .. }) => Some(if report.error.is_some() {
                        crate::query_notification::Outcome::Failed
                    } else { crate::query_notification::Outcome::Finished }),
                    Err(_) => Some(crate::query_notification::Outcome::Failed),
                    _ => None,
                };
            }
            match result {
                Ok(Payload::Databases(names)) => { self.navigator.databases = names; self.navigator.loaded = true; }
                Err(e) if matches!(pending, Some(Pending::PlanPreview(_))) => {
                    if let Some(Pending::PlanPreview(changes)) = pending { self.changes_preview_error = Some((changes, e)); }
                }
                Err(e) => {
                    if matches!(pending, Some(Pending::Connect(_) | Pending::ConnectProfile { .. })) { self.protection.connection_failed(); }
                    if matches!(pending, Some(Pending::Table)) {
                        self.saved_selection = None;
                    }
                    if let Some(Pending::Query(index)) = pending && self.tabs[index].grid.fetching {
                        self.tabs[index].grid = Arc::default();
                        self.tabs[index].result_pages = Default::default();
                    }
                    if self.table.fetching { self.table = Arc::default(); }
                    self.status = "Operation failed".into();
                    self.error = Some(e);
                }
                Ok(Payload::Planned(plan)) => self.receive_plan(plan, pending),
                Ok(Payload::Applied { objects, refreshed }) => {
                    self.saved_selection = self
                        .selected
                        .and_then(|i| self.table.rows.get(i))
                        .and_then(|row| {
                            saved_row_identity(
                                &self.browse.table,
                                &self.columns,
                                row,
                                &self.changes,
                            )
                        })
                        .map(|keys| (self.browse.table.clone(), keys));
                    let saved = std::mem::take(&mut self.changes);
                    self.apply_saved_rows_to_query_results(&saved, refreshed.as_ref());
                    self.clear_change_history();
                    self.review = None;
                    self.status = "Changes saved".into();
                    match objects {
                        Some(Ok(objects)) => {
                            self.objects = objects;
                            self.language.invalidate();
                            self.refresh();
                        }
                        None => self.refresh(),
                        Some(Err(error)) => {
                            self.objects.clear();
                            self.error = Some(format!("Changes saved, but schema refresh failed: {error}"));
                        }
                    }
                }
                Ok(Payload::Connected {
                    dialect,
                    engine,
                    label,
                    database,
                    objects,
                    schemas,
                }) => {
                    self.clear_change_history();
                    self.csv_preview = None;
                    self.csv_review = None;
                    self.csv_mapping = csv_mapping::Mapping::default();
                    let (recent, identity) = match pending {
                        Some(Pending::ConnectProfile { recent, identity }) => {
                            (recent, Some(identity))
                        }
                        Some(Pending::Connect(recent)) => (recent, None),
                        _ => (None, None),
                    };
                    self.active_profile = identity;
                    if let Some(path) = recent {
                        self.prefs.recent.retain(|p| p != &path);
                        self.prefs.recent.insert(0, path);
                        self.prefs.recent.truncate(12);
                    }
                    self.edit = None;
                    self.json_editor = None;
                    self.date_picker = None;
                    self.rename = None;
                    self.add_column = None;
                    self.alter_column = None;
                    self.index_draft = None;
                    self.new_table = None;
                    self.table_rename = None;
                    self.modify_table = None;
                    self.selected_column = None;
                    self.selected_columns.clear();
                    self.structure_search.clear();
                    self.label = label;
                    self.connected_database = database;
                    self.engine = engine;
                    self.session_dialect = Some(dialect);
                    self.schemas = schemas;
                    self.objects = objects;
                    self.language.invalidate();
                    self.safe = false;
                    self.protection.connected(self.is_production());
                    self.skip_destructive_confirm = false;
                    self.destructive_confirm = None;
                    self.table = Arc::default();
                    self.table_loaded = false;
                    self.columns.clear();
                    self.indexes.clear();
                    self.triggers.clear();
                    self.selected_index = None;
                    self.selected_indexes.clear();
                    self.browse = Browse::default();
                    self.table_tabs.clear();
                    self.active_table_tab = None;
                    self.foreign_keys.clear();
                    for tab in &mut self.tabs {
                        tab.grid = Arc::default();
                        tab.result_pages = Default::default();
                        tab.results.clear();
                        tab.edit_target = None;
                        tab.executed_sql = None;
                        tab.chart = Default::default();
                        tab.result_search.cancel();
                        tab.formatter = Default::default();
                        tab.pins.clear();
                        tab.selected_pin = None;
                    }
                    self.status = "Connected".into();
                    self.connections = false;
                    if let Some(object) = self.objects.first() {
                        self.open_table(object.name.clone());
                    }
                    if std::mem::take(&mut self.show_recovered_on_connect) {
                        self.show_query();
                    }
                }
                Ok(Payload::Table {
                    details_loaded,
                    sql: _,
                    parameters: _,
                    grid,
                    columns,
                    indexes,
                    triggers,
                    foreign_keys,
                }) => {
                    self.status = format!(
                        "{} rows loaded in {:.1} ms",
                        grid.rows.len(),
                        grid.elapsed.as_secs_f64() * 1000.0
                    );
                    let streamed = self.table.stream_id != 0 && self.table.stream_id == grid.stream_id;
                    self.table = Arc::new(grid);
                    self.table_loaded = true;
                    self.columns = columns;
                    self.details_loaded = details_loaded;
                    self.details_requested = false;
                    self.indexes = indexes;
                    self.selected_index = None;
                    self.selected_indexes.clear();
                    self.triggers = triggers;
                    self.foreign_keys = foreign_keys;
                    if !streamed { self.row_selection.clear(); }
                    let streamed_selection = streamed.then_some(self.selected).flatten();
                    self.selected = self.saved_selection.take().and_then(|(table, keys)| {
                        if table != self.browse.table {
                            return None;
                        }
                        find_saved_row(&self.table, &keys)
                    }).or(streamed_selection);
                    if !self.columns.iter().any(|c| c.name == self.filter_column) {
                        self.filter_column = self
                            .columns
                            .first()
                            .map(|c| c.name.clone())
                            .unwrap_or_default();
                    }
                    self.cache_table_result();
                }
                Ok(Payload::Query {
                    dialect,
                    report,
                    objects,
                    schemas,
                }) => {
                    let streamed_query = matches!(pending, Some(Pending::Query(index)) if self.tabs[index].grid.fetching && report.grids.iter().any(|grid| grid.stream_id == self.tabs[index].grid.stream_id));
                    self.session_dialect = Some(dialect);
                    self.schemas = schemas;
                    self.status = format!(
                        "{} statements completed · {:.1} ms",
                        report.grids.len(),
                        report.elapsed.as_secs_f64() * 1000.0
                    );
                    if let Some(Pending::Query(index)) = pending {
                        self.tabs[index].result_view = if report.error.is_some() { ResultView::Message } else { ResultView::Data };
                        let tab = &mut self.tabs[index];
                        tab.result_search.cancel();
                        let streamed_id = tab.grid.stream_id;
                        if streamed_id == 0 { tab.result_pages = Default::default(); }
                        tab.error_highlight = tab.execution_source.take().and_then(|(source, base)| {
                            (source == tab.sql && report.error.is_some()).then_some(())?;
                            crate::editor::error_token_range(&source, base.checked_add(report.error_offset?)?)
                        });
                        self.tabs[index].result_error = report.error.clone();
                        let streamed_index = report.grids.iter().position(|grid| streamed_id != 0 && grid.stream_id == streamed_id).unwrap_or(0);
                        self.tabs[index].results = report.grids;
                        self.tabs[index].result_index = streamed_index;
                        self.tabs[index].selected_pin = None;
                        let grid = self.tabs[index].results.get(streamed_index).cloned().unwrap_or_default();
                        let tab = &mut self.tabs[index];
                        tab.result_pages.promote(&mut tab.grid, &grid);
                        tab.grid = grid;
                    }
                    self.error = report.error;
                    match objects {
                        None => {}
                        Some(Ok(objects)) => {
                            self.objects = objects;
                            self.language.invalidate();
                        }
                        Some(Err(error)) => {
                            self.objects.clear();
                            let warning = format!(
                                "Schema refresh failed after execution: {error}. Query results are retained. Review execution results before retrying writes."
                            );
                            self.error = Some(match self.error.take() {
                                Some(execution_error) => format!("{execution_error}\n\n{warning}"),
                                None => warning,
                            });
                        }
                    }
                    if let Some(Pending::Query(index)) = pending {
                        self.update_query_edit_target(index);
                    }
                    if !streamed_query {
                        self.row_selection.clear();
                        self.selected = None;
                    }
                }
                Ok(Payload::Imported(count)) => {
                    self.csv_preview = None;
                    self.csv_review = None;
                    self.status = format!("Imported {count} CSV rows");
                    if !self.browse.table.is_empty() {
                        self.refresh();
                    }
                }
                Ok(Payload::ImportTarget(object)) => {
                    self.status = format!("Import destination ready: {}", object.name);
                    if let Some(preview) = &self.csv_preview {
                        self.csv_mapping = csv_mapping::Mapping::new(
                            object.name,
                            object.columns,
                            &preview.columns,
                            preview.options.header,
                        );
                        self.csv_mapping.schema = object.schema;
                    }
                }
                Ok(Payload::CsvPreview(preview)) => {
                    self.status = format!("Previewed {} CSV rows", preview.rows.len());
                    let (table, columns) = if self
                        .csv_preview
                        .as_ref()
                        .is_some_and(|old| old.path == preview.path)
                    {
                        (
                            self.csv_mapping.table.clone(),
                            self.csv_mapping.columns.clone(),
                        )
                    } else {
                        (String::new(), Vec::new())
                    };
                    let schema = if table.is_empty() { None } else { self.csv_mapping.schema.clone() };
                    self.csv_mapping = csv_mapping::Mapping::new(
                        table,
                        columns,
                        &preview.columns,
                        preview.options.header,
                    );
                    self.csv_mapping.schema = schema;
                    self.csv_preview = Some(preview);
                }
                Ok(Payload::ScriptOpened { path, sql }) => {
                    let activate = self.finish_cell_edit();
                    let mut tab = QueryTab::new(sql);
                    tab.saved(path.clone(), tab.sql.clone());
                    self.tabs.push(tab);
                    if activate {
                        self.activate_query(self.tabs.len() - 1);
                    }
                    self.status = format!("Opened SQL: {}", path.display());
                }
                Ok(Payload::ScriptSaved { path, sql, tab_id }) => {
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .chain(self.closed_tabs.iter_mut())
                        .find(|t| t.id == tab_id)
                    {
                        tab.saved(path.clone(), sql);
                    }
                    self.query_library.invalidate();
                    self.status = format!("Saved SQL: {}", path.display())
                }
                Ok(Payload::TableDetails { name, indexes, triggers }) => {
                    if name == self.browse.table {
                        self.indexes = indexes;
                        self.selected_index = None;
                        self.selected_indexes.clear();
                        self.triggers = triggers;
                        self.details_loaded = true;
                        self.status = "Table details loaded".into();
                        self.cache_table_result();
                    }
                }
                Ok(Payload::Definition { name, sql }) => {
                    self.ddl_preview = Some((name, sql));
                }
                Ok(Payload::Schema { objects, schemas }) => {
                    self.install_schema_catalog(objects, schemas, matches!(pending, Some(Pending::Schema)));
                }
                #[cfg(target_arch = "wasm32")]
                Ok(Payload::Download { bytes, format }) => self.download_table(&bytes, format),
                Ok(Payload::Exported(path)) => {
                    self.status = format!("Exported to {}", path.display())
                }
            }
        }
        while let Ok(action) = self.files_rx.try_recv() {
            // Browser file reads are independent of database requests. Never discard
            // a completed import merely because a query is still running.
            #[cfg(target_arch = "wasm32")]
            let action = match action {
                FileAction::BrowserExportDone(result) => {
                    self.browser_export.borrow_mut().take();
                    match result { Ok(name) => self.status = format!("Download requested: {name}"), Err(error) => self.error = Some(error) }
                    continue;
                }
                FileAction::BrowserCsv(path, source) if self.pending.is_some() => {
                    // A query may start while the browser picker/read is pending.
                    // Retain the selected snapshot until the database worker is free.
                    let _ = self.files_tx.send(FileAction::BrowserCsv(path, source));
                    break;
                }
                FileAction::BrowserScript(name, sql) => {
                    let activate = self.finish_cell_edit();
                    let mut tab = QueryTab::new(sql);
                    tab.source_name = Some(name.clone());
                    self.tabs.push(tab);
                    if activate { self.activate_query(self.tabs.len() - 1); }
                    self.status = format!("Imported SQL: {name}");
                    continue;
                }
                FileAction::BrowserDownload(name) => {
                    self.status = format!("Download requested: {name}");
                    continue;
                }
                action => action,
            };
            #[cfg(not(target_arch = "wasm32"))]
            if let FileAction::SidebarExportDestination(epoch, path) = action {
                self.finish_sidebar_export(epoch, path);
                continue;
            }
            if self.pending.is_some() {
                self.error = Some(
                    "A database operation is running. Try the file action again when it finishes."
                        .into(),
                );
                continue;
            }
            match action {
                #[cfg(target_arch = "wasm32")]
                FileAction::BrowserScript(..) | FileAction::BrowserDownload(..) | FileAction::BrowserExportDone(..) => unreachable!(),
                FileAction::QueryLibraryError(error) => self.error = Some(error),
                FileAction::QueryDirectory(path) => { self.prefs.query_directory = Some(path); self.query_library.invalidate(); self.shared_preferences_dirty = true; }
                FileAction::ProfilePath(generation, field, path) => {
                    self.connection_manager.set_path(generation, field, path)
                }
                FileAction::OpenScript(path) => {
                    self.dispatch(Command::OpenScript(path), Pending::Export)
                }
                FileAction::SaveScript(path, sql, tab_id, expected) => self.dispatch(
                    Command::SaveScript {
                        path,
                        sql,
                        tab_id,
                        expected,
                    },
                    Pending::Export,
                ),
                #[cfg(target_arch = "wasm32")]
                FileAction::BrowserCsv(path, source) => self.dispatch(Command::PreviewCsv { path, options: Default::default(), source: Some(source) }, Pending::Export),
                FileAction::PreviewCsv(path) => self.dispatch(
                    Command::PreviewCsv {
                        path,
                        options: Default::default(),
                        source: None,
                    },
                    Pending::Export,
                ),
                #[cfg(target_arch = "wasm32")]
                FileAction::BrowserDatabase(name, bytes) => self.dispatch(Command::OpenBrowserDatabase { name, bytes }, Pending::Connect(None)),
                FileAction::Open(path) => self.dispatch(
                    Command::Open(Some(path.clone())),
                    Pending::Connect(Some(path)),
                ),
                #[cfg(not(target_arch = "wasm32"))]
                FileAction::SidebarExportDestination(..) => unreachable!(),
                FileAction::ExportTable(path, browse, label, format) => {
                    if self.label != label {
                        self.error = Some("Connection changed while choosing the export destination. Start export again.".into());
                    } else {
                        #[cfg(not(target_arch = "wasm32"))]
                        self.dispatch(Command::ExportTable { path, browse, format }, Pending::Export);
                        #[cfg(target_arch = "wasm32")]
                        { let _ = path; self.dispatch(Command::DownloadTable { browse, format }, Pending::Export); }
                    }
                }
                FileAction::Export(path, grid, format) => {
                    self.dispatch(Command::Export { path, grid, format }, Pending::Export)
                }
            }
        }
    }

    fn open_table(&mut self, name: String) {
        if (self.browse.table != name || self.view == View::Query)
            && self.defer_navigation(NavigationAction::Table(name.clone())) { return; }
        self.compact_panel = 0;
        if self.pending.is_some() {
            return;
        }
        if !self.finish_cell_edit() {
            return;
        }
        self.prepare_table(name);
        if !self.table_loaded { self.refresh(); }
    }

    fn prepare_table(&mut self, name: String) {
        self.remember_table_tab();
        if self.restore_table_tab(&name) { return; }
        // Reuse one preview for ordinary table browsing, never discard other
        // relationship previews as a side effect.
        let replace = self.table_tabs.iter().find(|tab| Some(tab.id) == self.active_table_tab && !tab.kept)
            .or_else(|| self.table_tabs.iter().rev().find(|tab| !tab.kept)).map(|tab| tab.id);
        if let Some(id) = replace { self.table_tabs.retain(|tab| tab.id != id); }
        self.prepare_new_table(name);
    }

    fn prepare_new_table(&mut self, name: String) {
        self.table_loaded = false;
        self.table = Arc::default();
        self.columns.clear();
        self.indexes.clear();
        self.triggers.clear();
        self.foreign_keys.clear();
        self.selected = None;
        self.row_selection.clear();
        self.selected_index = None;
        self.selected_indexes.clear();
        self.active_table_tab = None;
        self.filter_rules.clear();
        self.filter_rules_original.clear();
        self.filters_visible = false;
        self.focus_page_grid = false;
        self.table_display_name = self
            .objects
            .iter()
            .find(|object| object.name == name)
            .map(|object| (name.clone(), object.display_name().to_owned()));
        self.saved_selection = None;
        self.rename = None;
        self.selected_column = None;
        self.selected_columns.clear();
        self.structure_search.clear();
        self.browse = Browse {
            limit: self.prefs.page_size,
            table: name,
            ..Default::default()
        };
        self.filter.clear();
        self.view = View::Data;
        self.remember_table_tab();
    }

    fn follow_foreign_key(&mut self, key: &db::foreign_keys::ForeignKey, columns: &[String], row: &[Value]) {
        if self.pending.is_some() || !self.finish_cell_edit() { return; }
        let Some(filters) = key.filters(columns, row) else { return; };
        let dialect = crate::sql::Dialect::for_engine(&self.engine);
        if matches!(dialect, crate::sql::Dialect::Mysql(_)) && key.schema.as_ref() != self.schemas.selected.as_ref() {
            self.error = Some("This relationship points to another database. Open that database before following it.".into());
            return;
        }
        let name = if matches!(dialect, crate::sql::Dialect::Postgres) {
            let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
            key.schema.as_ref().map_or_else(|| quote(&key.table), |schema| format!("{}.{}", quote(schema), quote(&key.table)))
        } else { key.table.clone() };
        // Configure the target before dispatch: never issue an unfiltered first load.
        self.remember_table_tab();
        self.prepare_new_table(name);
        self.browse.filters = filters.clone();
        self.filter_rules_table = self.browse.table.clone();
        self.filter_rules = filters.clone();
        self.filter_rules_original = filters.into_iter().map(Some).collect();
        self.filters_visible = true;
        self.refresh();
    }

    fn current_table_name(&self) -> &str {
        self.table_display_name
            .as_ref()
            .filter(|(name, _)| name == &self.browse.table)
            .map(|(_, display)| display.as_str())
            .unwrap_or(&self.browse.table)
    }

    fn change_table_page(&mut self, next: bool) {
        if self.view != View::Data || self.pending.is_some() || self.browse.table.is_empty() {
            return;
        }
        let offset = if next {
            if !self.table.truncated || self.table.rows.len() != self.browse.page_size() { return; }
            let Some(offset) = self.browse.offset.checked_add(self.browse.page_size()) else { return; };
            offset
        } else {
            self.browse.offset.saturating_sub(self.browse.page_size())
        };
        if offset == self.browse.offset || !self.finish_cell_edit() { return; }
        self.browse.offset = offset;
        self.refresh();
    }

    fn refresh(&mut self) {
        if !self.finish_cell_edit() {
            return;
        }
        if self.pending.is_some() || self.browse.table.is_empty() {
            return;
        }
        self.table = Arc::default();
        self.table_loaded = false;
        self.columns.clear();
        self.indexes.clear();
        self.triggers.clear();
        self.foreign_keys.clear();
        self.selected_index = None;
        self.selected_indexes.clear();
        self.selected_column = None;
        self.selected_columns.clear();
        self.row_selection.clear();
        self.selected = None;
        self.dispatch(Command::Browse(self.browse.clone()), Pending::Table);
    }

    fn run_query(&mut self, all: bool) {
        #[cfg(unix)]
        if self.matrix.as_ref().and_then(|b|b.edit.as_ref()).is_some_and(|e|e.streaming) {
            self.error = Some("Finish or stop the AI edit before running SQL.".into());
            return;
        }
        #[cfg(unix)]
        if let Some(bridge) = &mut self.matrix { bridge.running_tab = None; }

        if self.pending.is_some() {
            return;
        }
        if self.view != View::Query {
            self.show_query();
            self.tabs[self.tab].focus_editor = true;
            return;
        }
        let tab = &self.tabs[self.tab];
        let Some(range) = crate::sql::execution_range_for_dialect(
            &tab.sql,
            tab.cursor.clone(),
            all,
            self.session_dialect.unwrap_or_else(|| crate::sql::Dialect::for_engine(&self.engine)),
        ) else {
            return;
        };
        let source_offset =
            range.start + tab.sql[range.clone()].len() - tab.sql[range.clone()].trim_start().len();
        let sql = match self
            .session_dialect
            .unwrap_or_else(|| crate::sql::Dialect::for_engine(&self.engine))
        {
            crate::sql::Dialect::Mysql(mode) => {
                match crate::sql::mysql::execution_text(&tab.sql, range, mode) {
                    Ok(sql) => sql,
                    Err(error) => {
                        self.error = Some(error);
                        return;
                    }
                }
            }
            _ => tab.sql[range].trim().to_owned(),
        };
        if sql.is_empty() {
            return;
        }
        let run = DestructiveRun {
            invalidate_tables: Vec::new(),
            tab_id: self.tabs[self.tab].id,
            source: (self.tabs[self.tab].sql.clone(), source_offset),
            findings: Vec::new(),
            sql,
            skip_for_session: false,
        };
        self.execute_query(run);
    }

    /// Sends previously prepared editor SQL, after any destructive-statement confirmation.
    fn execute_query(&mut self, run: DestructiveRun) {
        if self.pending.is_some() || self.protection.modal_open() { return; }
        let Some(tab) = self.tabs.iter().position(|tab| tab.id == run.tab_id) else { return; };
        if self.safe || self.protection.mode == query_protection::Mode::Silent { self.execute_query_authorized(run); return; }
        if self.protect_command(Command::Query { sql: run.sql.clone(), safe: self.safe }, Pending::Query(tab)).is_none() {
            self.protection.defer_query(run);
            return;
        }
        self.execute_query_authorized(run);
    }

    fn execute_query_authorized(&mut self, run: DestructiveRun) {
        if self.pending.is_some() {
            return;
        }
        // The confirmation is modal, but never execute into a tab that has since closed.
        let Some(tab) = self.tabs.iter().position(|tab| tab.id == run.tab_id) else {
            return;
        };
        self.tab = tab;
        let DestructiveRun { sql, source, invalidate_tables, .. } = run;
        self.tabs[self.tab].error_highlight = None;
        self.tabs[self.tab].execution_source = Some(source);
        self.tabs[self.tab].executed_sql = Some(sql.clone());
        // Staged changes belong to the workspace, not to this result snapshot.
        // Preserve them across reruns; the planner still checks the original row.
        if !self.finish_cell_edit() { return; }
        self.show_query();
        self.invalidate_context_table_snapshots(&invalidate_tables);
        self.dispatch_authorized(
            Command::Query {
                sql,
                safe: self.safe,
            },
            Pending::Query(self.tab),
        );
    }

    fn grid(&self) -> Arc<Grid> {
        if self.view == View::Query {
            self.tabs[self.tab].result_pages
                .grid(&self.tabs[self.tab].grid)
        } else {
            self.table.clone()
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn preview_csv_dialog(&self, ctx: &egui::Context) {
        let tx = self.files_tx.clone();
        let viewport = ctx.viewport_id();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("CSV", &["csv"])
                .pick_file()
            {
                let _ = tx.send(FileAction::PreviewCsv(path));
                ctx.request_repaint_of(viewport);
            }
        });
    }

    fn csv_preview_window(&mut self, ctx: &egui::Context) {
        let import_supported = self.supports_csv_import();
        let Some(preview) = &self.csv_preview else {
            return;
        };
        let mut open = true;
        let mut options = preview.options;
        let mut target = None;
        egui::Window::new("CSV preview").id(egui::Id::new((ctx.viewport_id(), "CSV preview")))
            .open(&mut open)
            .default_size([760.0, 420.0])
            .show(ctx, |ui| {
                ui.label(
                    preview
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                );
                if import_supported {
                    ui.weak("Review the mapping before importing. No changes until you confirm.");
                } else {
                    ui.weak(format!("CSV preview is available. Importing into {} is not supported yet.", self.engine));
                }
                if let Some(source) = &preview.source {
                    ui.weak(format!("Source snapshot · {} bytes", source.bytes)).on_hover_text("Changing the original file will not change this preview. Reopen the file to load a new version.");
                }
                ui.horizontal(|ui| {
                    ui.label("Destination");
                    ui.add_enabled_ui(self.pending.is_none(), |ui| {
                        egui::ComboBox::from_id_salt("csv-target-table")
                            .selected_text(if self.csv_mapping.table.is_empty() {
                                "Select a table…"
                            } else {
                                &self.csv_mapping.table
                            })
                            .show_ui(ui, |ui| {
                                for object in self.objects.iter().filter(|o| o.kind == "table") {
                                    if ui
                                        .selectable_label(
                                            self.csv_mapping.table == object.name,
                                            &object.name,
                                        )
                                        .clicked()
                                    {
                                        target = Some(object.name.clone());
                                    }
                                }
                            });
                    });
                    match self.csv_mapping.validate() {
                        Ok(count) => {
                            ui.weak(format!("{count} columns mapped"));
                        }
                        Err(error) => {
                            ui.colored_label(ui.visuals().warn_fg_color, error);
                        }
                    }
                });
                ui.label(format!(
                    "{} columns · {} preview rows{}",
                    preview.columns.len(),
                    preview.rows.len(),
                    if preview.more {
                        " · more rows in file"
                    } else {
                        ""
                    }
                ));
                ui.add_enabled_ui(self.pending.is_none(), |ui| {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut options.header, "First row is header");
                        egui::ComboBox::from_id_salt("csv-delimiter")
                            .selected_text(format!(
                                "Delimiter: {}",
                                if options.delimiter == b'\t' {
                                    "Tab".into()
                                } else {
                                    (options.delimiter as char).to_string()
                                }
                            ))
                            .show_ui(ui, |ui| {
                                for (value, label) in [
                                    (b',', "Comma"),
                                    (b';', "Semicolon"),
                                    (b'\t', "Tab"),
                                    (b'|', "Pipe"),
                                ] {
                                    ui.selectable_value(&mut options.delimiter, value, label);
                                }
                            });
                        egui::ComboBox::from_id_salt("csv-quote")
                            .selected_text(format!("Quote: {}", options.quote as char))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut options.quote, b'"', "Double quote");
                                ui.selectable_value(&mut options.quote, b'\'', "Single quote");
                            });
                        ui.weak("UTF-8");
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.csv_empty_as_null, "Empty fields become NULL").on_hover_text("Otherwise empty fields stay empty text. The database converts CSV text using each destination column type.");
                    if self.engine == "PostgreSQL" {
                        ui.checkbox(&mut self.csv_postgres_inserts, "Use INSERT (supports row-level security)")
                            .on_hover_text("Batches rows through INSERT so PostgreSQL applies row policies. COPY is faster for tables without row-level security.");
                    }
                    if ui.add_enabled(import_supported && !self.safe && self.pending.is_none() && options == preview.options && self.csv_mapping.validate().is_ok(), egui::Button::new("Review import…")).clicked()
                        && let Some(source) = &preview.source {
                        let request = db::csv_import::Request {
                            schema: self.csv_mapping.schema.clone(),
                            source: source.clone(), options, table: self.csv_mapping.table.clone(), columns: self.csv_mapping.columns.clone(),
                            destinations: self.csv_mapping.destinations.clone(), empty_as_null: self.csv_empty_as_null, postgres_inserts: self.csv_postgres_inserts,
                        };
                        let import_sql = match self.engine.as_str() {
                            "PostgreSQL" => request.postgres_sql(),
                            "MySQL" | "MariaDB" => request.mysql_sql(),
                            _ => request.sql(),
                        };
                        match import_sql {
                            Ok(sql) => {
                                let mut bytes = 0;
                                let mut samples: Vec<String> = preview.rows.iter().take(10).map(|row| {
                                    let values = request.values(row);
                                    let size: usize = values.iter().map(|v| match v { Value::Text(t) => t.len(), _ => 8 }).sum();
                                    bytes += size;
                                    if bytes > 32_768 { "-- Large row omitted from the visual sample; its full value will be imported.".into() }
                                    else if self.engine == "PostgreSQL" { request.source_sample(row) }
                                    else if matches!(self.engine.as_str(), "MySQL" | "MariaDB") {
                                        crate::review_sql::readable_dialect(&sql, &values, self.session_dialect.unwrap_or(crate::sql::Dialect::for_engine(&self.engine)))
                                    } else { crate::review_sql::expand(&sql, &values) }
                                }).collect();
                                if self.engine == "PostgreSQL" { samples.insert(0, sql); }
                                self.csv_review = Some((request, samples));
                            }
                            Err(error) => self.error = Some(error),
                        }
                    }
                });
                egui::ScrollArea::both()
                    .max_height(340.0)
                    .show_viewport(ui, |ui, viewport| {
                        let cell = egui::vec2(170.0, 24.0);
                        let origin = ui.cursor().min;
                        ui.set_min_size(egui::vec2(
                            cell.x * preview.columns.len() as f32,
                            cell.y * (preview.rows.len() + 2) as f32,
                        ));
                        let start_row = (viewport.min.y / cell.y).floor().max(0.0) as usize;
                        let end_row =
                            ((viewport.max.y / cell.y).ceil() as usize).min(preview.rows.len() + 2);
                        let start_col = (viewport.min.x / cell.x).floor().max(0.0) as usize;
                        let end_col =
                            ((viewport.max.x / cell.x).ceil() as usize).min(preview.columns.len());
                        for row in start_row..end_row {
                            for column in start_col..end_col {
                                let rect = egui::Rect::from_min_size(
                                    origin
                                        + egui::vec2(column as f32 * cell.x, row as f32 * cell.y),
                                    cell,
                                );
                                if row == 0 {
                                    let selected = self.csv_mapping.destinations[column];
                                    ui.scope_builder(
                                        egui::UiBuilder::new().max_rect(rect.shrink(2.0)),
                                        |ui| {
                                            egui::ComboBox::from_id_salt(("csv-map", column))
                                                .width(cell.x - 8.0)
                                                .selected_text(
                                                    selected
                                                        .and_then(|i| {
                                                            self.csv_mapping.columns.get(i)
                                                        })
                                                        .map_or("Do not import", |c| {
                                                            c.name.as_str()
                                                        }),
                                                )
                                                .show_ui(ui, |ui| {
                                                    ui.selectable_value(
                                                        &mut self.csv_mapping.destinations[column],
                                                        None,
                                                        "Do not import",
                                                    );
                                                    for (index, target) in self
                                                        .csv_mapping
                                                        .columns
                                                        .iter()
                                                        .enumerate()
                                                        .filter(|(_, c)| !c.generated)
                                                    {
                                                        ui.selectable_value(
                                                            &mut self.csv_mapping.destinations
                                                                [column],
                                                            Some(index),
                                                            format!(
                                                                "{} · {}",
                                                                target.name, target.data_type
                                                            ),
                                                        );
                                                    }
                                                });
                                        },
                                    );
                                    continue;
                                }
                                let painter =
                                    ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                                if row == 0 || row % 2 == 0 {
                                    painter.rect_filled(rect, 0.0, ui.visuals().faint_bg_color);
                                }
                                let value = if row == 1 {
                                    &preview.columns[column]
                                } else {
                                    &preview.rows[row - 2][column]
                                };
                                let text: String = value.chars().take(120).collect();
                                painter.text(
                                    rect.left_center() + egui::vec2(5.0, 0.0),
                                    egui::Align2::LEFT_CENTER,
                                    text,
                                    egui::FontId::monospace(12.0),
                                    ui.visuals().text_color(),
                                );
                                painter.line_segment(
                                    [rect.right_top(), rect.right_bottom()],
                                    ui.visuals().widgets.noninteractive.bg_stroke,
                                );
                            }
                        }
                    });
            });
        let reload = (options != preview.options).then(|| preview.path.clone());
        if let Some(path) = reload {
            self.dispatch(
                Command::PreviewCsv {
                    path,
                    options,
                    source: preview.source.clone(),
                },
                Pending::Export,
            );
        } else if let Some(table) = target {
            // Do not keep a previous destination's mapping while metadata loads.
            self.csv_mapping = csv_mapping::Mapping::new(
                table.clone(),
                Vec::new(),
                &preview.columns,
                preview.options.header,
            );
            self.dispatch(Command::ImportTarget(table), Pending::ImportMetadata);
        }
        if !open {
            self.csv_preview = None;
        }
    }

    fn refresh_current_view(&mut self) {
        if self.pending.is_some() || self.review.is_some() {
            return;
        }
        if self.defer_navigation(NavigationAction::Refresh) { return; }
        if self.view == View::Query || self.browse.table.is_empty() {
            self.refresh_schema();
        } else {
            self.refresh();
        }
    }

    fn dialog_owns_workspace_shortcuts(&self) -> bool {
        #[cfg(unix)]
        if self.matrix_interaction_locked() || self.matrix_connector_open() { return true; }
        self.query_monitor.open || self.ddl_preview.is_some() || self.json_editor.is_some() || self.date_picker.is_some() || self.query_library.owns_keyboard() || self.navigator.open || self.connections || self.review.is_some() || matches!(self.pending, Some(Pending::Plan(_))) || self.history
            || self.settings_open || self.protection.modal_open() || self.destructive_confirm.is_some() || self.close_table_confirmation.is_some() || self.navigation_confirmation.is_some()
            || (self.rename.is_some() && !self.rename_inline)
            || self.add_column.is_some()
            || self.alter_column.is_some()
            || self.index_draft.is_some()
            || self.new_table.is_some()
            || self.table_rename.is_some()
            || self.modify_table.is_some()
            || self.csv_preview.is_some()
            || self.csv_review.is_some()
            || self.sidebar_export.is_some()
            || self.result_share.is_some()
    }

    fn workspace_shortcuts(&mut self, ctx: &egui::Context) {
        if self.settings_open || self.protection.modal_open() { return; }
        #[cfg(unix)]
        if self.matrix_interaction_locked() || self.matrix_connector_open() { return; }
        if self.close_table_confirmation.is_some() || crate::session_windows::close_confirmation_open(ctx) { return; }
        // Import windows own the keyboard, including their first visible frame.
        if self.ddl_preview.is_some()
            || self.json_editor.is_some()
            || self.date_picker.is_some()
            || self.csv_preview.is_some()
            || self.csv_review.is_some()
            || self.sidebar_export.is_some()
            || self.result_share.is_some()
        {
            return;
        }
        if self.destructive_confirm.is_some() {
            // The confirmation owns the keyboard. Swallow run chords so holding
            // or repeating them can never execute the SQL under review.
            ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Enter);
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter);
            });
            return;
        }
        if matches!(self.pending, Some(Pending::Plan(_))) {
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.worker.cancel();
            }
            return;
        }
        if self.review.is_some() {
            // Review owns confirmation; Run All must never execute the editor
            // behind it, including on the first frame before egui assigns focus.
            ctx.input_mut(|i| {
                i.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::Enter,
                )
            });
            let save = ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::S)
                    || i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)
                    || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)
            });
            if save { self.save_changes(false); }
            if self.pending.is_none() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.review = None;
            }
            return;
        }
        let renaming_query = self.sidebar_section == 1
            && ((ctx.content_rect().width() >= 720.0 && !self.prefs.sidebar_hidden) || self.compact_panel == 1)
            && self.query_library.renaming_inline();
        if self.dialog_owns_workspace_shortcuts() || renaming_query { return; }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Period)) {
            self.request_query_cancel(ctx);
            return;
        }
        if ctx.input_mut(|i| {
            i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::P,
            )
        }) {
            self.preview_changes();
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::P)) {
            self.open_navigator(false);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)) {
            self.open_navigator(true);
            return;
        }
        if !self.dialog_owns_workspace_shortcuts()
            && ctx.input_mut(|i| {
                i.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::J,
                )
            })
        {
            self.open_result_share(ctx, false, None);
            return;
        }
        self.workspace_tab_shortcuts(ctx);
        self.staged_history_shortcuts(ctx);
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::R)) {
            self.refresh_schema();
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::R)) {
            self.refresh_current_view();
        }
        if ctx.input_mut(|i| {
            i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::O,
            )
        }) && self.pending.is_none()
        {
            self.script_dialog(ctx, false);
        }
        if ctx.input_mut(|i| {
            i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::Backspace,
            )
        }) {
            self.discard_changes();
        }

        if ctx.input_mut(|i| {
            i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::S,
            )
        }) {
            if self.view == View::Query { self.save_query_file(ctx, true); } else { self.save_changes(true); }
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            if self.view == View::Query && self.changes.is_empty() && self.edit.is_none() {
                self.save_query_file(ctx, false);
            } else {
                self.save_changes(false);
            }
        }
        // Consume the more specific chord first: Cmd+Shift+Enter must not become Run Current.
        if ctx.input_mut(|i| {
            i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::Enter,
            )
        }) {
            self.run_query(true);
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)) {
            if self.review.is_some() {
                self.save_changes(false);
            } else {
                self.run_query(false);
            }
        }
        if ctx.input_mut(|i| {
            i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::T,
            )
        }) {
            self.reopen_tab();
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::T)) {
            self.new_tab();
        }
        if self.view == View::Data
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::I))
        {
            self.add_insert();
        }
        if self.view == View::Data
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::D))
        {
            self.duplicate_selected();
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::E)) {
            if !self.closed_tabs.is_empty() { self.reopen_tab(); } else { self.show_query(); }
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::W)) {
            self.close_active_tab_or_window(ctx);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::O))
            && self.pending.is_none()
        {
            self.file_dialog(ctx, false);
        }
        let activity_modifiers = activity_shortcut_modifiers(ctx);
        if ctx.input_mut(|i| i.consume_key(activity_modifiers, egui::Key::C)) {
            self.prefs.activity_visible = !self.prefs.activity_visible;
            self.shared_preferences_dirty = true;
        }
        if self.view == View::Data
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
            && self.finish_cell_edit()
        {
            self.filters_visible = true;
            self.focus_filter = true;
        }
        if self.view == View::Query {
            let results_focused = self.tabs[self.tab].result_search.has_focus(ctx)
                || self.tabs[self.tab].result_grid_focus.is_some_and(|id| ctx.memory(|m| m.has_focus(id)));
            if !results_focused && self.tabs[self.tab].search.open
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                self.tabs[self.tab].search.open = false;
                self.tabs[self.tab].focus_editor = true;
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
                self.tabs[self.tab].focus_editor = false;
                if results_focused {
                    if !self.tabs[self.tab].grid.fetching {
                    let tab = &mut self.tabs[self.tab];
                    tab.result_view = ResultView::Data;
                    tab.result_search.open = true;
                    tab.result_search.focus = true;
                    }
                } else {
                    let search = &mut self.tabs[self.tab].search;
                    search.open = true;
                    search.focus = true;
                }
            }
            if ctx.input_mut(|i| {
                i.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    egui::Key::G,
                )
            }) {
                if results_focused { if self.tabs[self.tab].result_search.open { self.tabs[self.tab].result_search.step = -1; } }
                else { self.tabs[self.tab].search.action = Some(crate::find::Action::Previous); }
            } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::G)) {
                if results_focused { if self.tabs[self.tab].result_search.open { self.tabs[self.tab].result_search.step = 1; } }
                else { self.tabs[self.tab].search.action = Some(crate::find::Action::Next); }
            }
        }
    }

    fn destructive_confirmation(&mut self, ctx: &egui::Context) {
        if self.destructive_confirm.is_none() {
            return;
        }
        let production = self.is_production();
        let name = self.active_connection_name().to_owned();
        let Some(run) = &mut self.destructive_confirm else {
            return;
        };
        let mut confirmed = false;
        let mut cancelled = false;
        let modal = egui::Modal::new(egui::Id::new((ctx.viewport_id(), "destructive-sql-confirmation"))).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(280.0, 580.0));
            let context_action = !run.invalidate_tables.is_empty();
            let dropping = context_action && run.sql.starts_with("DROP TABLE");
            let count = run.invalidate_tables.len();
            let action_label = if context_action {
                format!("{} {} {}", if dropping { "Drop" } else { "Truncate" }, count, if count == 1 { "table" } else { "tables" })
            } else { "Run anyway".to_owned() };
            ui.heading(if context_action { format!("{action_label}?") } else { "Review destructive SQL".to_owned() });
            ui.add(egui::Label::new(RichText::new(format!("{name} · {}", self.engine)).weak()).truncate()).on_hover_text(&name);
            ui.add_space(10.0);
            ui.label(if dropping { "Permanently remove the selected tables and all their data." }
                else if context_action { "Remove every row from the selected tables. Table structures are kept." }
                else { "These statements can remove or rewrite data." });
            ui.add_space(4.0);
            if context_action && matches!(self.engine.as_str(), "MySQL" | "MariaDB") {
                ui.weak("Commits immediately, including any open SQL transaction. This cannot be undone from Rustable.");
            } else {
                ui.weak("Changes commit immediately unless you started a transaction. This cannot be undone from Rustable.");
            }
            if !run.invalidate_tables.is_empty() {
                ui.add_space(6.0);
                crate::controls::table_surface(ui, |ui| {
                    crate::controls::table_header_background(ui, 26.0);
                    TableBuilder::new(ui).id_salt("affected-context-tables").striped(true)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .column(TableColumn::remainder().clip(true)).max_scroll_height(96.0)
                        .header(26.0, |mut row| { row.col(|ui| { ui.strong(format!("Affected tables ({})", run.invalidate_tables.len())); }); })
                        .body(|body| body.rows(24.0, run.invalidate_tables.len(), |mut row| {
                            let name = &run.invalidate_tables[row.index()];
                            row.col(|ui| { ui.add(egui::Label::new(RichText::new(name).monospace()).truncate()).on_hover_text(name); });
                        }));
                });
            }
            if production {
                ui.colored_label(ui.visuals().warn_fg_color, "This is a Production connection.");
            }
            ui.add_space(10.0);
            ui.strong("SQL preview");
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 400.0).clamp(80.0, 220.0)).show(ui, |ui| {
                for (index, finding) in run.findings.iter().enumerate() {
                    ui.push_id(("destructive-finding", index), |ui| {
                        egui::Frame::new().fill(ui.visuals().extreme_bg_color).inner_margin(8.0).corner_radius(5).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if !context_action { ui.label(finding.reason); ui.add_space(4.0); }
                            ui.add(egui::Label::new(crate::editor::layout(ui, &finding.statement.as_str(), ui.available_width())).selectable(true));
                        });
                    });
                    ui.add_space(4.0);
                }
            });
            if context_action && run.findings.first().is_some_and(|finding| finding.statement.ends_with('…')) {
                ui.weak("Preview shortened. The full SQL is in the query tab.");
            }
            if !production && run.invalidate_tables.is_empty() {
                ui.checkbox(&mut run.skip_for_session, "Don't ask again for this connection until it reconnects");
            }
            ui.add_space(12.0);
            ui.separator();
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // No keyboard shortcut confirms: repeated Run must never execute this review.
                // The safe choice is highlighted; the destructive one is plain with red text.
                confirmed = ui.add(egui::Button::new(RichText::new(action_label).color(ui.visuals().error_fg_color))
                    .min_size(egui::vec2(0.0, crate::controls::BUTTON_HEIGHT))).clicked();
                cancelled = ui.add(crate::icons::primary_shortcut_button(ui, "Cancel", false, ".")).on_hover_text("Escape").clicked();
            });
        });
        cancelled |= modal.should_close();
        if confirmed {
            if let Some(run) = self.destructive_confirm.take() {
                if run.skip_for_session && !production {
                    self.skip_destructive_confirm = true;
                }
                self.execute_query(run);
            }
        } else if cancelled {
            self.destructive_confirm = None;
            if let Some(tab) = self.tabs.get_mut(self.tab) {
                tab.focus_editor = true;
            }
        }
    }

    fn commit_csv_import(&mut self) {
        if !self.supports_csv_import() || self.safe || self.pending.is_some() {
            return;
        }
        if let Some((request, _)) = &self.csv_review {
            let request = request.clone();
            self.dispatch(
                Command::ImportCsv {
                    request,
                    safe: self.safe,
                },
                Pending::Import,
            );
        }
    }

    fn csv_import_review(&mut self, ctx: &egui::Context) {
        let import_supported = self.supports_csv_import();
        let Some((request, samples)) = &self.csv_review else {
            return;
        };
        let mut commit = false;
        let mut close = false;
        let importing = matches!(self.pending, Some(Pending::Import));
        egui::Modal::new(egui::Id::new((ctx.viewport_id(), "csv-import-review"))).show(ctx, |ui| {
            ui.set_max_width(700.0);
            ui.heading(format!("Import into {}", request.table));
            if !import_supported { ui.weak(format!("Importing into {} is not supported yet.", self.engine)); }
            ui.label("All source rows will be inserted in one transaction. An error or cancellation rolls back the entire import.");
            if matches!(self.engine.as_str(), "MySQL" | "MariaDB") {
                ui.weak("Experimental · Requires an InnoDB table without triggers and permission to inspect its triggers. Unsupported server expressions are rejected before inserting rows.");
            }
            ui.weak(if self.engine == "PostgreSQL" { "Import command followed by up to 10 source rows with destination column names. Quoted values are CSV text; the database converts them to column types." } else { "Up to 10 inserts shown below. Remaining rows use the same column mapping." });
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for (index, sample) in samples.iter().enumerate() {
                    ui.push_id(("import-review-sample", index), |ui| {
                        let is_sql = self.engine != "PostgreSQL" || index == 0;
                        if self.engine == "PostgreSQL" && index <= 1 {
                            ui.strong(if index == 0 { "Import command" } else { "Mapped source rows" });
                        }
                        if is_sql {
                            if clipboard_button(ui).on_hover_text("Copy import SQL").clicked() { ui.ctx().copy_text(sample.clone()); }
                            ui.add(egui::Label::new(crate::editor::layout(ui, &sample.as_str(), ui.available_width())).selectable(true));
                        } else {
                            ui.add(egui::Label::new(RichText::new(sample).monospace()).wrap().selectable(true));
                        }
                    });
                }
            });
            if let Some(error) = &self.error {
                egui::Frame::new().fill(ui.visuals().extreme_bg_color).inner_margin(8.0).show(ui, |ui| {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                    ui.weak("Your source and mapping are retained. Return to mapping to adjust the import.");
                });
            }
            if importing {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Importing rows…");
                    if ui.button("Cancel import").clicked() { self.worker.cancel(); }
                });
            }
            ui.horizontal(|ui| {
                commit = ui.add_enabled(import_supported && !self.safe && self.pending.is_none(), egui::Button::new("Import all rows")).on_hover_text(format!("{} or {}", crate::icons::shortcut(ui.ctx(), false, "Enter"), crate::icons::shortcut(ui.ctx(), false, "S"))).clicked();
                close = ui.add_enabled(!importing, egui::Button::new("Back to mapping")).on_hover_text("Escape").clicked();
            });
        });
        // Exact chords prevent Shift+Enter (run all) from confirming an import.
        ctx.input_mut(|i| {
            i.events.retain(|event| {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } = event
                    && matches!(key, egui::Key::Enter | egui::Key::S)
                    && modifiers.command
                    && !modifiers.shift
                    && !modifiers.alt
                    && !(modifiers.ctrl && modifiers.mac_cmd)
                {
                    commit = true;
                    false
                } else {
                    true
                }
            });
            close |= i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
        });
        if close && !importing {
            self.csv_review = None;
        } else if commit {
            self.commit_csv_import();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn export_table_dialog(&self, ctx: &egui::Context, format: db::ExportFormat) {
        if !self.supports_table_export() {
            return;
        }
        let tx = self.files_tx.clone();
        let viewport = ctx.viewport_id();
        let ctx = ctx.clone();
        let browse = self.browse.clone();
        let label = self.label.clone();
        let (name, extension) = match format {
            db::ExportFormat::Csv | db::ExportFormat::CsvCustom(_) => ("CSV", "csv"),
            db::ExportFormat::Json => ("JSON", "json"),
            db::ExportFormat::Sql => ("SQL inserts", "sql"),
        };
        std::thread::spawn(move || {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter(name, &[extension])
                .set_file_name(format!("table.{extension}"))
                .save_file()
            {
                let _ = tx.send(FileAction::ExportTable(path, browse, label, format));
                ctx.request_repaint_of(viewport);
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn script_dialog(&self, ctx: &egui::Context, save: bool) {
        let tab_id = self.tabs[self.tab].id;
        let source_path = self.tabs[self.tab].source_path.clone();
        let saved_sql = self.tabs[self.tab].saved_sql.clone();
        let tx = self.files_tx.clone();
        let viewport = ctx.viewport_id();
        let ctx = ctx.clone();
        let sql = if save {
            Some(self.tabs[self.tab].sql.clone())
        } else {
            None
        };
        let directory = self.query_directory();
        let name = self.tabs[self.tab]
            .source_name
            .clone()
            .unwrap_or_else(|| "query.sql".into());
        std::thread::spawn(move || {
            if save && let Err(error) = std::fs::create_dir_all(&directory) {
                let _ = tx.send(FileAction::QueryLibraryError(error.to_string()));
                ctx.request_repaint_of(viewport);
                return;
            }
            let dialog = rfd::FileDialog::new().set_directory(directory).add_filter("SQL script", &["sql"]);
            let action = if let Some(sql) = sql {
                dialog.set_file_name(name).save_file().map(|path| {
                    let expected = source_path
                        .zip(saved_sql)
                        .map(|(path, sql)| crate::script_file::SaveSource { path, sql });
                    FileAction::SaveScript(path, sql, tab_id, expected)
                })
            } else {
                dialog.pick_file().map(FileAction::OpenScript)
            };
            if let Some(action) = action {
                let _ = tx.send(action);
                ctx.request_repaint_of(viewport);
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn json_export_dialog(&self, ctx: &egui::Context) {
        let tx = self.files_tx.clone();
        let viewport = ctx.viewport_id();
        let ctx = ctx.clone();
        let grid = self.grid();
        std::thread::spawn(move || {
            if let Some(path) = rfd::FileDialog::new().add_filter("JSON", &["json"])
                .set_file_name("results.json").save_file() {
                let _ = tx.send(FileAction::Export(path, grid, db::ExportFormat::Json));
                ctx.request_repaint_of(viewport);
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn file_dialog(&self, ctx: &egui::Context, export: bool) {
        let tx = self.files_tx.clone();
        let viewport = ctx.viewport_id();
        let ctx = ctx.clone();
        let grid = self.grid();
        std::thread::spawn(move || {
            let action = if export {
                rfd::FileDialog::new()
                    .add_filter("CSV", &["csv"])
                    .set_file_name("results.csv")
                    .save_file()
                    .map(|p| FileAction::Export(p, grid, db::ExportFormat::Csv))
            } else {
                rfd::FileDialog::new()
                    .add_filter("SQLite database", &["db", "sqlite", "sqlite3"])
                    .add_filter("All files", &["*"])
                    .pick_file()
                    .map(FileAction::Open)
            };
            if let Some(action) = action {
                let _ = tx.send(action);
                ctx.request_repaint_of(viewport);
            }
        });
    }

    fn log_activity(&mut self, message: String) {
        let seconds = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            % 86400;
        self.activity.push_back(format!(
            "-- {:02}:{:02}:{:02} UTC\n{}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60,
            bounded_log_text(&message)
        ));
        while self.activity.len() > 200 {
            self.activity.pop_front();
        }
    }

    fn activity_panel(&mut self, ui: &mut egui::Ui) {
        if self.prefs.activity_visible {
            let max_height = (ui.available_height() - 180.0).max(80.0);
            let id = egui::Id::new((ui.ctx().viewport_id(), "activity-log-pane"));
            crate::pane_sizes::restore(ui.ctx(), id, self.prefs.pane_sizes.activity, 180.0, 1);
            egui::TopBottomPanel::bottom(id)
                .resizable(true)
                .default_height(180.0)
                .height_range(80.0..=max_height)
                .show_inside(ui, |ui| self.activity_log(ui));
            self.shared_preferences_dirty |= crate::pane_sizes::record_drag(
                ui.ctx(),
                id,
                &mut self.prefs.pane_sizes.activity,
                1,
            );
        }
    }

    fn activity_log(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("SQL activity");
            if ui.small_button("Clear").clicked() {
                self.activity.clear();
            }
            if ui
                .add(crate::icons::widget("x"))
                .on_hover_text("Hide activity log")
                .clicked()
            {
                self.prefs.activity_visible = false; self.shared_preferences_dirty = true;
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("activity-scroll")
            // Keep the user's panel height even when the log has little content.
            // Shrinking this viewport makes TopBottomPanel persist the content
            // height instead of the dragged height on the very next frame.
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if self.activity.is_empty() {
                    ui.weak("Executed SQL will appear here.");
                }
                for entry in &self.activity {
                    ui.add(
                        egui::Label::new(crate::editor::layout(ui, entry, ui.available_width()))
                            .wrap()
                            .selectable(true),
                    );
                }
            });
    }

    fn query_action_visible(&self, ctx: &egui::Context) -> bool {
        self.view == View::Query && (ctx.content_rect().width() >= 720.0 || self.compact_panel == 0)
    }

    #[cfg(test)]
    fn connection_status(&mut self, ui: &mut egui::Ui) {
        self.connection_status_with_transaction(ui, self.worker.transaction_state());
    }

    fn connection_status_with_transaction(&mut self, ui: &mut egui::Ui, transaction: db::TransactionState) {
        let style = self.active_connection_style();
        let fill = Color32::from_rgb(style.color[0], style.color[1], style.color[2]);
        let ink = if fill.intensity() > 0.6 {
            Color32::BLACK
        } else {
            Color32::WHITE
        };
        let right_controls = crate::icons::toolbar_group_width(2) + crate::icons::toolbar_group_width(2) + 6.0;
        // The AI menu is a third item in the right-aligned control strip.
        // Reserve its width and inter-item gap before giving the pill the rest.
        #[cfg(unix)]
        let right_controls = right_controls + if self.matrix.is_some() { matrix::TOOLBAR_BUTTON_WIDTH + 6.0 } else { 0.0 };
        let width = (ui.available_width() - right_controls - ui.spacing().item_spacing.x).max(1.0);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, crate::icons::TOOLBAR_GROUP_HEIGHT), egui::Sense::click());
        #[cfg(unix)]
        if self.matrix_interaction_locked() {
            self.matrix_working_bar(ui.ctx(), rect, transaction);
            return;
        }
        let painter = ui.painter().with_clip_rect(rect);
        let active = self.pending.is_some();
        let dark = ui.visuals().dark_mode;
        let ink = if active { if dark { Color32::from_rgb(226, 239, 252) } else { Color32::from_rgb(24, 43, 70) } } else { ink };
        let background = if active {
            if dark { Color32::from_rgb(14, 27, 46) } else { Color32::from_rgb(226, 237, 249) }
        } else { fill };
        if !transaction.blocks_replacement() {
            painter.rect_filled(rect, rect.height() / 2.0, background);
        }
        if self.pending.is_some() && !transaction.blocks_replacement() {
            // Query totals and network throughput are unknown here. Animate a
            // repeating activity pattern, never an invented completion fraction.
            paint_connection_activity(&painter, rect, self.started.elapsed().as_secs_f32(), ink);
        }
        let progress = self.worker.progress();
        let elapsed = if progress.active {
            progress.elapsed
        } else {
            self.started.elapsed()
        };
        let timing = if self.pending.is_some() {
            format!("{:.1}s", elapsed.as_secs_f64())
        } else {
            self.last_operation_ms
                .map(|ms| format!("{ms:.1} ms"))
                .unwrap_or_else(|| "Ready".into())
        };
        let name = self.active_connection_name();
        let location = if self.view == View::Query {
            format!("Query {}", self.tab + 1)
        } else {
            self.current_table_name().to_owned()
        };
        let database = self
            .connected_database
            .as_ref()
            .map(|database| format!("DB {database}  ·  "))
            .unwrap_or_default();
        let label = format!(
            "{}{}{}  |  {}  ·  {}{}  ·  {}",
            style.environment.to_uppercase(),
            if self.safe_mode_active() { " · SAFE MODE" } else { "" },
            match self.worker.transaction_state() {
                db::TransactionState::Disconnected => db::TransactionState::Disconnected.label(),
                _ => "", // Open/failed transactions take over this connection pill.
            },
            self.engine,
            database,
            name,
            location
        );
        let text_rect = egui::Rect::from_min_max(
            rect.min + egui::vec2(10.0, 0.0),
            egui::pos2(
                (rect.right() - 100.0).max(rect.left() + 10.0),
                rect.bottom(),
            ),
        );
        if transaction.blocks_replacement() {
            transaction_indicator::paint(ui, rect, transaction, &label, &timing);
        } else {
        painter.with_clip_rect(text_rect).text(
            text_rect.left_center(),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::monospace(11.0),
            ink,
        );
        painter.text(
            rect.right_center() - egui::vec2(10.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            timing,
            egui::FontId::monospace(11.0),
            ink,
        );
        }
        if response
            .on_hover_text(format!(
                "{}\n{}{}{}\nClick to edit connection appearance",
                self.label,
                self.status,
                transaction_indicator::guidance(transaction),
                if self.pending.is_some() && progress.active && progress.rows > 0 {
                    format!(
                        "\n{} rows decoded · {:.1} KiB decoded (not network bytes)",
                        progress.rows,
                        progress.decoded_bytes as f64 / 1024.0
                    )
                } else {
                    String::new()
                }
            ))
            .clicked()
        {
            if !self.child_window {
                self.select_manager_profile(self.active_profile_id());
            }
            self.connections = true;
        }
        if self.pending.is_some() && !self.query_action_visible(ui.ctx())
            && ui
                .add(crate::icons::widget("x"))
                .on_hover_text(format!("Cancel database operation · {}", crate::icons::shortcut(ui.ctx(), false, ".")))
                .clicked()
        {
            self.request_query_cancel(ui.ctx());
        }
    }

    fn safe_mode_toggle(&mut self, ui: &mut egui::Ui, width: Option<f32>) {
        self.protection_menu(ui, width);
    }

    fn edit_toolbar(&mut self, ui: &mut egui::Ui) {
        let editable = self.pending.is_none() && (!self.changes.is_empty() || self.edit.is_some());
        crate::icons::toolbar_group(ui, 3, |ui| {
            let discard = ui
                .add_enabled_ui(editable, |ui| {
                    crate::icons::button(ui, "circle-x", crate::icons::TOOLBAR_BUTTON, false)
                })
                .inner;
            if discard
                .on_hover_text(format!(
                    "Discard all changes · {}",
                    crate::icons::shortcut(ui.ctx(), true, "Backspace")
                ))
                .clicked()
            {
                self.discard_changes();
            }
            let preview = ui
                .add_enabled_ui(editable, |ui| {
                    crate::icons::button(ui, "eye", crate::icons::TOOLBAR_BUTTON, false)
                })
                .inner;
            if preview.clicked() {
                self.preview_changes();
            }
            preview.context_menu(|ui| self.staged_changes_list(ui));
            preview.on_hover_text(format!("Preview changes as SQL ({}) · {}
Right-click to inspect or remove individual changes",
                self.changes.len(),
                crate::icons::shortcut(ui.ctx(), true, "P")
            ));
            let save = ui
                .add_enabled_ui(editable && !self.safe, |ui| {
                    crate::icons::button(ui, "list-upload", crate::icons::TOOLBAR_BUTTON, false)
                })
                .inner;
            if save
                .on_hover_text(format!(
                    "Save changes · {}",
                    crate::icons::shortcut(ui.ctx(), false, "S")
                ))
                .clicked()
            {
                self.save_changes(false);
            }
        });
    }

    fn staged_changes_list(&mut self, ui: &mut egui::Ui) {
        ui.label(format!("{} pending changes", self.changes.len()));
        let mut remove = None;
        egui::ScrollArea::vertical()
            .max_height(300.0)
            .show(ui, |ui| {
                for (index, change) in self.changes.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                self.pending.is_none(),
                                crate::icons::widget("x"),
                            )
                            .on_hover_text("Remove this staged change")
                            .clicked()
                        {
                            remove = Some(index);
                        }
                        let description = match change {
                            Change::InsertRow { table, .. } => {
                                format!("Insert row into {table}")
                            }
                            Change::DeleteRow { table, .. } => {
                                format!("Delete row from {table}")
                            }
                            Change::Cell {
                                table,
                                column,
                                value,
                                ..
                            } => format!(
                                "{table}.{column} = {}",
                                db::preview(value, 80)
                            ),
                            Change::RenameColumn {
                                table,
                                from,
                                to,
                            } => {
                                format!("Rename {table}.{from} → {to}")
                            }
                            Change::DropColumn { table, column } => {
                                format!("Remove column {table}.{column}")
                            }
                            Change::AlterColumn { table, column, .. } => {
                                format!("Alter {table}.{column}")
                            }
                            Change::CreateIndex { table, name, .. } => {
                                format!("Create index {name} on {table}")
                            }
                            Change::DropIndex { table, name } => {
                                format!("Drop index {name} on {table}")
                            }
                            Change::AddColumn { table, definition } => {
                                format!(
                                    "Add {table}.{} · {}",
                                    definition.name,
                                    definition.data_type
                                )
                            }
                            Change::CreateTable { .. } | Change::RenameTable { .. }
                            | Change::AddForeignKey { .. } | Change::DropForeignKey { .. } => {
                                describe_change(change).unwrap_or_default()
                            }
                        };
                        ui.label(description);
                    });
                }
            });
        if let Some(index) = remove {
            self.changes.remove(index);
            self.record_changes();
            self.review = None;
        }
    }

    fn toolbar(&mut self, ctx: &egui::Context) {
        self.toolbar_with_transaction(ctx, self.worker.transaction_state());
    }

    fn toolbar_with_transaction(&mut self, ctx: &egui::Context, transaction: db::TransactionState) {
        egui::TopBottomPanel::top(egui::Id::new((ctx.viewport_id(), "toolbar")))
            .exact_height(44.0)
            .show(ctx, |ui| {
                if self.dialog_owns_workspace_shortcuts() {
                    #[cfg(unix)]
                    if self.matrix_interaction_locked() { ui.visuals_mut().disabled_alpha=0.82; }
                    ui.disable();
                }
                ui.add_space(4.0);
                #[cfg(unix)]
                if self.matrix_interaction_locked() && ctx.content_rect().width() < 1000.0 {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), crate::icons::TOOLBAR_GROUP_HEIGHT), egui::Sense::hover());
                    self.matrix_working_bar(ctx, rect, transaction);
                    return;
                }
                if ctx.content_rect().width() < 720.0 {
                    ui.horizontal(|ui| {
                        if ui.selectable_label(self.compact_panel == 1, "Items").clicked() { self.compact_panel = if self.compact_panel == 1 { 0 } else { 1 }; }
                        if ui.button("SQL").on_hover_text("Open SQL editor").clicked() { self.compact_panel = 0; self.open_sql(); }
                        if ui.selectable_label(self.compact_panel == 2, "Inspector").clicked() { self.compact_panel = if self.compact_panel == 2 { 0 } else { 2 }; }
                        #[cfg(unix)]
                        self.matrix_toolbar(ui);
                        ui.menu_button("More", |ui| {
                            if ui.button("Find anything").clicked() { self.open_navigator(false); ui.close(); }
                            if ui.button(if cfg!(target_arch = "wasm32") { "Open SQLite copy…" } else { "Open SQLite…" }).clicked() { self.file_dialog(ctx, false); ui.close(); }
                            if ui.button("SQL activity").clicked() { self.prefs.activity_visible = !self.prefs.activity_visible; self.shared_preferences_dirty = true; ui.close(); }
                            self.edit_toolbar(ui);
                            self.safe_mode_toggle(ui, None);
                            if ui.button("Settings…").clicked() { self.settings_open = true; ui.close(); }
                        });
                        if self.pending.is_some() && !self.query_action_visible(ctx) && ui.add(crate::icons::shortcut_button("Cancel", false, ".", None)).on_hover_text(format!("Cancel database operation · {}", crate::icons::shortcut(ui.ctx(), false, "."))).clicked() { self.request_query_cancel(ctx); }
                        if transaction.blocks_replacement() {
                            let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(1.0), crate::icons::TOOLBAR_GROUP_HEIGHT), egui::Sense::hover());
                            transaction_indicator::paint(ui, rect, transaction, "", "");
                            response.on_hover_text(transaction_indicator::guidance(transaction));
                        }
                    });
                    return;
                }
                ui.horizontal(|ui| {
                    // Equal breathing room between the status pill and each button side.
                    ui.spacing_mut().item_spacing.x = 10.0;
                    crate::icons::toolbar_group(ui, 2, |ui| {
                        if crate::icons::button(ui, "panel-left", crate::icons::TOOLBAR_BUTTON, !self.prefs.sidebar_hidden)
                            .on_hover_text(if self.prefs.sidebar_hidden { "Show sidebar" } else { "Hide sidebar" }).clicked() {
                            self.prefs.sidebar_hidden = !self.prefs.sidebar_hidden;
                            self.shared_preferences_dirty = true;
                        }
                        if toolbar_action(ui, 0, self.connections).on_hover_text("Connections").clicked() {
                            self.connections = true;
                        }
                    });
                    self.edit_toolbar(ui);
                    toolbar_group(ui, |ui| {
                    self.safe_mode_toggle(ui, Some(crate::icons::TOOLBAR_BUTTON.x));
                    if toolbar_action(ui, 1, self.navigator.open)
                        .on_hover_text(format!("Browse databases · {} · Find anything: {}", crate::icons::shortcut(ui.ctx(), false, "K"), crate::icons::shortcut(ui.ctx(), false, "P")))
                        .clicked() { self.open_navigator(true); }
                    if toolbar_action(ui, 2, self.view == View::Query)
                        .on_hover_text("Open SQL editor")
                        .clicked()
                    {
                        self.open_sql();
                    }
                    });
                    self.connection_status_with_transaction(ui, transaction);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        #[cfg(unix)]
                        self.matrix_toolbar(ui);
                        let activity_before = self.prefs.activity_visible;
                        pane_toggles::show(
                            ui,
                            &mut self.prefs.activity_visible,
                            &mut self.inspector,
                        );
                        self.shared_preferences_dirty |= activity_before != self.prefs.activity_visible;
                        crate::icons::toolbar_group(ui, 2, |ui| {
                            if toolbar_action(ui, 4, false)
                                .on_hover_text(format!(
                                    "Find anything · {}",
                                    crate::icons::shortcut(ui.ctx(), false, "P")
                                ))
                                .clicked()
                            {
                                self.open_navigator(false);
                            }
                            if ui
                                .add_enabled_ui(self.pending.is_none(), |ui| {
                                    toolbar_action(ui, 3, false)
                                })
                                .inner
                                .on_hover_text(format!(
                                    "Refresh · {}",
                                    crate::icons::shortcut(ui.ctx(), false, "R")
                                ))
                                .clicked()
                            {
                                self.refresh_current_view();
                            }
                        });
                    });
                });
            });
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        let compact = ctx.content_rect().width() < 720.0;
        let id = egui::Id::new((ctx.viewport_id(), if compact { "compact-sidebar" } else { "sidebar" }));
        crate::pane_sizes::restore(ctx, id, self.prefs.pane_sizes.sidebar, 220.0, 0);
        let width = ctx.available_rect().width();
        let mut frame = egui::Frame::side_top_panel(&ctx.style());
        // Match the gap below the section buttons (normal spacing plus 4 px).
        frame.inner_margin.top = (ctx.style().spacing.item_spacing.y + 4.0).round() as i8;
        egui::SidePanel::left(id)
            .frame(frame)
            .resizable(!compact)
            .default_width(if compact { width } else { 220.0 })
            .width_range(if compact { width..=width } else { 160.0..=360.0 })
            .show(ctx, |ui| {
                if self.dialog_owns_workspace_shortcuts() {
                    #[cfg(unix)]
                    if self.matrix_interaction_locked() { ui.visuals_mut().disabled_alpha=0.82; }
                    ui.disable();
                }
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                    ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
                    ui.visuals_mut().widgets.hovered.bg_stroke = egui::Stroke::NONE;
                    ui.visuals_mut().widgets.active.bg_stroke = egui::Stroke::NONE;
                    for (index, label) in ["Items", "Queries", "History"].iter().enumerate() {
                        let selected = self.sidebar_section == index;
                        if sidebar_section_button(ui, label, selected).clicked()
                        {
                            self.sidebar_section = index;
                        }
                    }
                });
                // Object rows remain quiet on hover; only the section tabs react.
                let resting = ui.visuals().widgets.inactive;
                ui.visuals_mut().widgets.hovered = resting;
                ui.visuals_mut().widgets.active = resting;
                ui.add_space(4.0);
                if self.sidebar_section == 2 {
                    self.history_sidebar(ui);
                    return;
                }
                if self.sidebar_section == 1 {
                    self.query_library_sidebar(ui);
                    return;
                }
                if !self.schemas.names.is_empty() {
                    let mut selected = self.schemas.selected.clone();
                    ui.add_enabled_ui(self.pending.is_none(), |ui| {
                        egui::ComboBox::from_id_salt("object-schema")
                            .width(ui.available_width())
                            .selected_text(selected.as_deref().unwrap_or("Select schema"))
                            .show_ui(ui, |ui| {
                                for schema in &self.schemas.names {
                                    ui.selectable_value(
                                        &mut selected,
                                        Some(schema.clone()),
                                        schema,
                                    );
                                }
                            })
                            .response
                            .on_hover_text("Browse objects in this schema");
                    });
                    if selected != self.schemas.selected
                        && let Some(schema) = selected
                    {
                        if matches!(self.engine.as_str(), "MySQL" | "MariaDB") {
                            self.open_database_workspace(schema);
                        } else {
                            self.dispatch(Command::SelectSchema(schema), Pending::Export);
                        }
                    }
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let response = ui.add_enabled(self.pending.is_none() && self.review.is_none(), crate::icons::widget("refresh-cw"));
                        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), "Refresh schema"));
                        if response.on_hover_text(format!("Refresh schema · {}\nReload tables, columns and definitions changed outside Rustable.", crate::icons::shortcut(ui.ctx(), true, "R")))
                            .clicked() { self.refresh_schema(); }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            sidebar_search(ui, &mut self.search, "Search for item…");
                        });
                    });
                });
                ui.add_space(4.0);
                let filter = crate::search::Query::new(&self.search);
                let changed_tables: std::collections::HashSet<&str> =
                    self.changes.iter().map(Change::table).collect();
                let mut open = None;
                let mut export = false;
                let mut table_action = None;
                let mut new_table = false;
                let mut table_rename: Option<(String, String)> = None;
                let mut modify_table: Option<String> = None;
                let can_create = self.can_stage_tables();
                let create_hint = if self.safe { "Turn off Safe mode to stage table changes." } else { "Stage a new table; the SQL is reviewed before it runs." };
                let new_table_item = |ui: &mut egui::Ui, new_table: &mut bool| {
                    if ui.add_enabled(can_create, egui::Button::new("New table…")).on_hover_text(create_hint).on_disabled_hover_text(create_hint).clicked() {
                        *new_table = true;
                        ui.close();
                    }
                };
                let can_modify = self.supports_table_export() && !self.safe_mode_active() && !self.has_pending_edits();
                let can_export = self.supports_table_export() && !cfg!(target_arch = "wasm32");
                enum CatalogRow<'a> {
                    Heading(&'static str, usize),
                    Object(&'a Object),
                    Column(&'a Object, &'a db::Column),
                    Group(&'a Object, &'static str, usize),
                    Index(&'a Object, usize, &'a db::Index),
                    ForeignKey(&'a Object, &'a db::foreign_keys::ForeignKey),
                    Trigger(&'a Object, &'a Object),
                    Note(&'a Object),
                }
                /// Navigation facts come from the row itself; keys are never decoded.
                struct NavRow { key: String, table: String, parent: Option<String>, object: bool, group: bool }
                fn nav_row(row: &CatalogRow) -> Option<NavRow> {
                    let nav = |key: String, o: &Object, parent: Option<String>, object, group| Some(NavRow { key, table: o.name.clone(), parent, object, group });
                    match row {
                        CatalogRow::Heading(..) => None,
                        CatalogRow::Object(o) => nav(o.name.clone(), o, None, true, false),
                        CatalogRow::Column(o, c) => nav(explorer::column_key(&o.name, &c.name), o, Some(o.name.clone()), false, false),
                        CatalogRow::Group(o, label, _) => nav(explorer::group_key(&o.name, label), o, Some(o.name.clone()), false, true),
                        CatalogRow::Note(o) => nav(explorer::item_key(&o.name, "#note"), o, Some(o.name.clone()), false, false),
                        CatalogRow::Index(o, _, i) => { let g = explorer::group_key(&o.name, "Indexes"); nav(explorer::item_key(&g, &i.name), o, Some(g), false, false) }
                        CatalogRow::ForeignKey(o, f) => { let g = explorer::group_key(&o.name, "Foreign keys"); nav(explorer::item_key(&g, &f.name), o, Some(g), false, false) }
                        CatalogRow::Trigger(o, t) => { let g = explorer::group_key(&o.name, "Triggers"); nav(explorer::item_key(&g, &t.name), o, Some(g), false, false) }
                    }
                }
                fn row_key(row: &CatalogRow) -> Option<String> { nav_row(row).map(|n| n.key) }
                let mut rows = Vec::with_capacity(self.objects.len() + 2);
                for (kind, title) in [("table", "Tables"), ("view", "Views")] {
                    rows.push(CatalogRow::Heading(title, self.objects.iter().filter(|o| o.kind == kind).count()));
                    for object in filter.ranked(self.objects.iter().filter(|o| o.kind == kind), |o| (o.display_name(), "")) {
                        rows.push(CatalogRow::Object(object));
                        // Only expanded nodes contribute child rows, so large catalogs stay cheap.
                        if !self.sidebar_expanded.contains(&object.name) { continue; }
                        rows.extend(object.columns.iter().map(|c| CatalogRow::Column(object, c)));
                        if object.kind != "table" { continue; }
                        // Details are loaded only for the open table; other tables offer to open it.
                        if self.browse.table != object.name {
                            rows.push(CatalogRow::Note(object));
                            continue;
                        }
                        let groups = [("Indexes", self.indexes.len()), ("Foreign keys", self.foreign_keys.len()), ("Triggers", self.triggers.len())];
                        for (label, count) in groups {
                            rows.push(CatalogRow::Group(object, label, count));
                            if !self.sidebar_expanded.contains(&explorer::group_key(&object.name, label)) { continue; }
                            match label {
                                "Indexes" => rows.extend(self.indexes.iter().enumerate().map(|(n, i)| CatalogRow::Index(object, n, i))),
                                "Foreign keys" => rows.extend(self.foreign_keys.iter().map(|f| CatalogRow::ForeignKey(object, f))),
                                _ => rows.extend(self.triggers.iter().map(|t| CatalogRow::Trigger(object, t))),
                            }
                        }
                    }
                }
                let mut generate: Option<(String, explorer::Generate)> = None;
                let mut index_action: Option<(usize, bool)> = None;
                let mut moved_to: Option<usize> = None;
                let index_flags: Vec<(bool, bool)> = if self.sidebar_expanded.contains(&explorer::group_key(&self.browse.table, "Indexes")) {
                    self.indexes.iter().map(|i| (self.index_editable(i), self.index_droppable(i))).collect()
                } else { Vec::new() };
                let keys_context = (self.view, self.active_table_tab, self.tab);
                if self.sidebar_keys_ctx.replace(keys_context).is_some_and(|previous| previous != keys_context) { self.sidebar_keys = false; }
                let pressed_at = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten());
                if pressed_at.is_some_and(|pos| !ui.max_rect().contains(pos)) { self.sidebar_keys = false; }
                if self.sidebar_keys && !self.dialog_owns_workspace_shortcuts() && ui.ctx().memory(|m| m.focused()).is_none() && self.pending.is_none() {
                    let (up, down, right, left, enter) = ui.input_mut(|i| {
                        let none = egui::Modifiers::NONE;
                        (i.consume_key(none, egui::Key::ArrowUp), i.consume_key(none, egui::Key::ArrowDown),
                         i.consume_key(none, egui::Key::ArrowRight), i.consume_key(none, egui::Key::ArrowLeft),
                         i.consume_key(none, egui::Key::Enter))
                    });
                    if up || down || right || left || enter {
                        // Built only when a key was consumed: no per-frame allocation.
                        let (positions, navs): (Vec<usize>, Vec<NavRow>) = rows.iter().enumerate().filter_map(|(at, row)| nav_row(row).map(|n| (at, n))).unzip();
                        let keys: Vec<String> = navs.iter().map(|n| n.key.clone()).collect();
                        let cursor = self.sidebar_cursor.clone();
                        if up || down {
                            if let Some(at) = explorer::step(&keys, cursor.as_deref(), if down { 1 } else { -1 }) {
                                if navs[at].object { self.sidebar_selection.click(&navs[at].table, false, false, Vec::new); }
                                self.sidebar_cursor = Some(keys[at].clone());
                                moved_to = Some(positions[at]);
                            }
                        } else if let Some(nav) = cursor.as_deref().and_then(|c| navs.iter().find(|n| n.key == c)) {
                            let expandable = nav.group || (nav.object && self.objects.iter().any(|o| o.name == nav.table && explorer::expandable(o)));
                            if right && expandable {
                                self.sidebar_expanded.insert(nav.key.clone());
                            } else if left {
                                if !self.sidebar_expanded.remove(&nav.key) {
                                    self.sidebar_cursor = nav.parent.clone().or(self.sidebar_cursor.take());
                                }
                            } else if enter {
                                open = Some(nav.table.clone());
                            }
                        }
                    }
                }
                // Registered before the rows, so rows and headings win the click and only free space opens this menu.
                let free_space = ui.interact(ui.available_rect_before_wrap(), egui::Id::new("sidebar-free-space"), egui::Sense::click());
                free_space.context_menu(|ui| {
                    ui.set_style(ui.ctx().style());
                    egui::containers::menu::menu_style(ui.style_mut());
                    new_table_item(ui, &mut new_table);
                });
                let mut scroll = egui::ScrollArea::vertical().id_salt(("object-list", &self.search));
                if let Some(offset) = self.sidebar_scroll_to.take() { scroll = scroll.vertical_scroll_offset(offset); }
                let scrolled = scroll.show_rows(ui, 22.0, rows.len(), |ui, range| {
                    for row in &rows[range] {
                        let object = match row {
                            CatalogRow::Column(object, column) => {
                                let key = explorer::column_key(&object.name, &column.name);
                                let Some(response) = paint_tree_row(ui, self.sidebar_cursor.as_deref() == Some(key.as_str()), &key, 40.0,
                                    &format!("{} : {}", column.name, column.data_type), if column.pk { "PK" } else { "" }, false, None) else { continue };
                                if primary_pressed(&response) {
                                    self.sidebar_cursor = Some(key);
                                    self.sidebar_keys = true;
                                }
                                response.context_menu(|ui| {
                                    ui.set_style(ui.ctx().style());
                                    egui::containers::menu::menu_style(ui.style_mut());
                                    if ui.button("Copy Name").clicked() {
                                        ui.ctx().copy_text(column.name.clone());
                                        ui.close();
                                    }
                                });
                                continue;
                            }
                            CatalogRow::Group(object, label, count) => {
                                let key = explorer::group_key(&object.name, label);
                                let expanded = self.sidebar_expanded.contains(&key);
                                let Some(response) = paint_tree_row(ui, self.sidebar_cursor.as_deref() == Some(key.as_str()), &key, 28.0,
                                    &format!("{label} ({count})"), "", true, Some(expanded)) else { continue };
                                if primary_pressed(&response) {
                                    if !self.sidebar_expanded.remove(&key) { self.sidebar_expanded.insert(key.clone()); }
                                    self.sidebar_cursor = Some(key);
                                    self.sidebar_keys = true;
                                }
                                continue;
                            }
                            CatalogRow::Index(object, at, index) => {
                                let key = row_key(row).unwrap_or_default();
                                let tag = if index.unique { "unique" } else { "" };
                                let Some(response) = paint_tree_row(ui, self.sidebar_cursor.as_deref() == Some(key.as_str()), &key, 52.0, &index.name, tag, false, None) else { continue };
                                let response = response.on_hover_text(format!("{}({})", index.name, index.columns.join(", ")));
                                if primary_pressed(&response) {
                                    self.sidebar_cursor = Some(key);
                                    self.sidebar_keys = true;
                                }
                                let (can_edit, can_drop) = index_flags.get(*at).copied().unwrap_or_default();
                                response.context_menu(|ui| {
                                    ui.set_style(ui.ctx().style());
                                    egui::containers::menu::menu_style(ui.style_mut());
                                    if ui.add_enabled(can_edit, egui::Button::new("Edit index…")).on_disabled_hover_text("Only plain column indexes can be edited here.").clicked() {
                                        index_action = Some((*at, true));
                                        ui.close();
                                    }
                                    if ui.add_enabled(can_drop, egui::Button::new("Drop index")).on_disabled_hover_text("Needs Safe mode off and a droppable index.").clicked() {
                                        index_action = Some((*at, false));
                                        ui.close();
                                    }
                                    if ui.button("Copy Name").clicked() {
                                        ui.ctx().copy_text(index.name.clone());
                                        ui.close();
                                    }
                                });
                                let _ = object;
                                continue;
                            }
                            CatalogRow::ForeignKey(_, fk) => {
                                let key = row_key(row).unwrap_or_default();
                                let label = format!("{} → {}", fk.name, fk.table);
                                let Some(response) = paint_tree_row(ui, self.sidebar_cursor.as_deref() == Some(key.as_str()), &key, 52.0, &label, "", false, None) else { continue };
                                let response = response.on_hover_text(format!("({}) → {}({})", fk.columns.join(", "), fk.table, fk.referenced_columns.join(", ")));
                                if primary_pressed(&response) {
                                    self.sidebar_cursor = Some(key);
                                    self.sidebar_keys = true;
                                }
                                continue;
                            }
                            CatalogRow::Trigger(_, trigger) => {
                                let key = row_key(row).unwrap_or_default();
                                let Some(response) = paint_tree_row(ui, self.sidebar_cursor.as_deref() == Some(key.as_str()), &key, 52.0, trigger.display_name(), "", false, None) else { continue };
                                if primary_pressed(&response) {
                                    self.sidebar_cursor = Some(key);
                                    self.sidebar_keys = true;
                                }
                                continue;
                            }
                            CatalogRow::Note(object) => {
                                let key = row_key(row).unwrap_or_default();
                                let Some(response) = paint_tree_row(ui, self.sidebar_cursor.as_deref() == Some(key.as_str()), &key, 28.0,
                                    "Open table to load indexes, keys and triggers", "", true, None) else { continue };
                                if primary_pressed(&response) {
                                    self.sidebar_cursor = Some(key);
                                    self.sidebar_keys = true;
                                    open = Some(object.name.clone());
                                }
                                continue;
                            }
                            CatalogRow::Heading(title, count) => {
                                let (rect, heading) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::click());
                                ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER,
                                    format!("{title} ({count})"), egui::FontId::proportional(11.0), MUTED);
                                if *title == "Tables" {
                                    let plus = egui::Rect::from_center_size(rect.right_center() - egui::vec2(14.0, 0.0), egui::vec2(20.0, 20.0));
                                    let response = ui.interact(plus, egui::Id::new("sidebar-new-table"), egui::Sense::click());
                                    let color = if !can_create { MUTED.gamma_multiply(0.5) } else if response.hovered() { ui.visuals().strong_text_color() } else { MUTED };
                                    ui.painter().text(plus.center(), egui::Align2::CENTER_CENTER, "+", egui::FontId::proportional(15.0), color);
                                    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, can_create, "New table"));
                                    if response.on_hover_text(create_hint).clicked() && can_create && self.pending.is_none() { new_table = true; }
                                }
                                heading.context_menu(|ui| {
                                    ui.set_style(ui.ctx().style());
                                    egui::containers::menu::menu_style(ui.style_mut());
                                    new_table_item(ui, &mut new_table);
                                });
                                continue;
                            }
                            CatalogRow::Object(object) => object,
                        };
                        let selected = if self.sidebar_selection.names.is_empty() {
                            self.browse.table == object.name && self.view != View::Query
                        } else { self.sidebar_selection.names.contains(&object.name) };
                        let changed = changed_tables.contains(object.name.as_str());
                        ui.add_enabled_ui(self.pending.is_none(), |ui| {
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 22.0),
                                egui::Sense::click(),
                            );
                            // Preserve row layout and IDs, but avoid shaping text,
                            // icons and tooltips for clipped catalog entries.
                            if !ui.is_rect_visible(rect) { return; }
                            // Item backgrounds reflect committed selection or pending edits,
                            // never hover state. Primary press below commits selection.
                            #[cfg(feature = "qa")]
                            if ui.ctx().data(|d| d.get_temp::<bool>(egui::Id::new("table-export-capture"))).unwrap_or(false) {
                                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("export-row", &object.name)), rect));
                            }
                            paint_sidebar_item(ui, rect, object.display_name(), selected, changed);
                            if explorer::expandable(object) {
                                let center = rect.left_center() + egui::vec2(5.0, 0.0);
                                let points = if self.sidebar_expanded.contains(&object.name) {
                                    vec![center + egui::vec2(-3.0, -1.5), center + egui::vec2(3.0, -1.5), center + egui::vec2(0.0, 2.5)]
                                } else {
                                    vec![center + egui::vec2(-1.5, -3.0), center + egui::vec2(-1.5, 3.0), center + egui::vec2(2.5, 0.0)]
                                };
                                ui.painter().add(egui::Shape::convex_polygon(points, MUTED, egui::Stroke::NONE));
                            }
                            navigator::paint_object_icon(ui.painter(), rect.left_center() + egui::vec2(14.0, 0.0), &object.kind, 13.0);
                            let response = response.on_hover_text(match &object.schema {
                                Some(schema) => format!("Schema: {schema}\n{}", object.name),
                                None => object.name.clone(),
                            });
                            let response = if let Some(error) = &object.metadata_error {
                                ui.painter().text(
                                    rect.right_center() - egui::vec2(8.0, 0.0),
                                    egui::Align2::RIGHT_CENTER,
                                    "!",
                                    egui::FontId::proportional(13.0),
                                    Color32::from_rgb(210, 150, 50),
                                );
                                response.on_hover_text(format!(
                                    "Column information unavailable: {error}"
                                ))
                            } else {
                                response
                            };
                            let response = if changed {
                                response.on_hover_text(format!("Pending changes · {} to review", crate::icons::shortcut(ui.ctx(), false, "S")))
                            } else {
                                response
                            };
                            if same_target_double_click(&response, egui::Id::new(("sidebar-table", &object.name)))
                                && let Some(tab) = self.table_tabs.iter_mut().find(|tab| Some(tab.id) == self.active_table_tab && tab.browse.table == object.name) { tab.kept = true; }
                            if primary_pressed(&response) {
                                self.sidebar_keys = true;
                                self.sidebar_cursor = Some(object.name.clone());
                                let chevron = response.interact_pointer_pos().is_some_and(|p| p.x < rect.left() + 11.0);
                                if chevron && explorer::expandable(object) {
                                    if !self.sidebar_expanded.remove(&object.name) { self.sidebar_expanded.insert(object.name.clone()); }
                                    return;
                                }
                                let modifiers = ui.input(|i| i.modifiers);
                                if (modifiers.command || modifiers.shift) && self.sidebar_selection.names.is_empty() && self.view != View::Query && !self.browse.table.is_empty() {
                                    self.sidebar_selection.context(&self.browse.table);
                                }
                                self.sidebar_selection.click(&object.name, modifiers.command, modifiers.shift,
                                    || rows.iter().filter_map(|row| match row { CatalogRow::Object(o) => Some(o.name.as_str()), _ => None }).collect());
                                if !modifiers.command && !modifiers.shift && (self.browse.table != object.name || self.view == View::Query) {
                                    open = Some(object.name.clone());
                                }
                            }
                            if response.secondary_clicked() {
                                self.sidebar_selection.context(&object.name);
                            }
                            response.context_menu(|ui| {
                                // Restore sidebar hover colors, then retain the same menu styling as grid cells.
                                ui.set_style(ui.ctx().style());
                                egui::containers::menu::menu_style(ui.style_mut());
                                let count = self.sidebar_selection.names.len().max(1);
                                if ui.add_enabled(count == 1, egui::Button::new("Open in New Tab")).clicked() {
                                    table_action = Some(table_export::Action::Open);
                                    ui.close();
                                }
                                if ui.add_enabled(count == 1, egui::Button::new("Show Definition")).clicked() {
                                    table_action = Some(table_export::Action::Definition);
                                    ui.close();
                                }
                                let copy_id = egui::Id::new(("sidebar-copy-names", &object.name, count));
                                let now = ui.input(|i| i.time);
                                let copied = ui.data(|d| d.get_temp::<f64>(copy_id)).is_some_and(|until| now < until);
                                let label = if copied { "Copied" } else if count == 1 { "Copy Name" } else { "Copy Names" };
                                if ui.add(egui::Button::new(label).min_size(egui::vec2(150.0, 0.0))).clicked() {
                                    ui.ctx().copy_text(self.sidebar_selection.names.iter().cloned().collect::<Vec<_>>().join("\n"));
                                    ui.data_mut(|d| d.insert_temp(copy_id, now + 1.5));
                                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(1500));
                                }
                                ui.menu_button("Generate", |ui| {
                                    for (label, what) in [("SELECT * … LIMIT 100", explorer::Generate::Select), ("INSERT template", explorer::Generate::Insert), ("DDL", explorer::Generate::Ddl)] {
                                        if matches!(what, explorer::Generate::Insert) && object.kind != "table" { continue; }
                                        let no_ddl = matches!(what, explorer::Generate::Ddl) && object.ddl.trim().is_empty();
                                        if ui.add_enabled(count == 1 && !no_ddl, egui::Button::new(label)).on_disabled_hover_text(if no_ddl { "No definition is loaded for this object." } else { "Select one object." }).clicked() {
                                            generate = Some((object.name.clone(), what));
                                            ui.close();
                                        }
                                    }
                                });
                                ui.separator();
                                new_table_item(ui, &mut new_table);
                                if ui.add_enabled(count == 1 && object.kind == "table" && can_create, egui::Button::new("Rename table…"))
                                    .on_hover_text(create_hint).on_disabled_hover_text(if self.safe { create_hint } else { "Select one table to rename it." }).clicked() {
                                    table_rename = Some((object.name.clone(), object.display_name().to_owned()));
                                    ui.close();
                                }
                                if ui.add_enabled(count == 1 && object.kind == "table" && can_create, egui::Button::new("Modify table…"))
                                    .on_disabled_hover_text(if self.safe { create_hint } else { "Select one table to modify it." }).clicked() {
                                    modify_table = Some(object.name.clone());
                                    ui.close();
                                }
                                ui.separator();
                                let label = if count > 1 { format!("Export {count} tables…") } else { "Export…".into() };
                                if ui.add_enabled(can_export, egui::Button::new(label)).clicked() {
                                    self.sidebar_selection.context(&object.name);
                                    export = true;
                                    ui.close();
                                }
                                ui.separator();
                                let only_tables = self.objects.iter().filter(|o| self.sidebar_selection.names.contains(&o.name))
                                    .all(|o| o.kind == "table");
                                for (action, verb) in [(table_export::Action::Truncate, "Truncate"), (table_export::Action::Drop, "Drop")] {
                                    let label = if count == 1 { format!("{verb} Table…") } else { format!("{verb} {count} Tables…") };
                                    if ui.add_enabled(can_modify && only_tables,
                                        egui::Button::new(RichText::new(label).color(ui.visuals().error_fg_color)))
                                        .on_hover_text("Review SQL before running. Requires safe mode off and no unsaved table edits.").clicked() {
                                        table_action = Some(action);
                                        ui.close();
                                    }
                                }
                            });
                        });
                    }
                });
                if let Some(row) = moved_to {
                    let height = 22.0 + ui.spacing().item_spacing.y;
                    let (top, view) = (scrolled.state.offset.y, scrolled.inner_rect.height());
                    let (start, end) = (row as f32 * height, row as f32 * height + height);
                    if start < top { self.sidebar_scroll_to = Some(start); }
                    else if end > top + view { self.sidebar_scroll_to = Some(end - view); }
                    if self.sidebar_scroll_to.is_some() { ui.ctx().request_repaint(); }
                }
                if let Some((at, edit)) = index_action
                    && let Some(index) = self.indexes.get(at).cloned() {
                    if edit { self.index_draft = Some(self.edit_index_draft(&index)); }
                    else { self.stage_index_drop(index.name); }
                }
                if let Some((name, what)) = generate {
                    match self.objects.iter().find(|o| o.name == name).ok_or_else(|| "Object not found".to_owned())
                        .and_then(|o| explorer::generate(&self.engine, o, what)) {
                        Ok(sql) => {
                            let activate = self.finish_cell_edit();
                            self.tabs.push(QueryTab::new(sql));
                            if activate { self.activate_query(self.tabs.len() - 1); }
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                if let Some(name) = open {
                    self.open_table(name);
                }
                if export { self.begin_sidebar_export(); }
                if new_table && self.pending.is_none() { self.new_table = Some(NewTableDraft::new(&self.engine)); }
                if let Some((table, current)) = table_rename {
                    self.table_rename = Some(RenameTableDraft { table, to: current.clone(), current, error: None });
                }
                if let Some(table) = modify_table { self.open_modify_table(table); }
                if let Some(action) = table_action { self.sidebar_table_action(action); }
            });
        if !compact { self.shared_preferences_dirty |=
            crate::pane_sizes::record_drag(ctx, id, &mut self.prefs.pane_sizes.sidebar, 0); }
    }

    fn footer(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom(egui::Id::new((ctx.viewport_id(), "status"))).exact_height(24.0).show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(10.0);
                if self.pending.is_some() { ui.add(egui::Spinner::new().size(12.0)); } else { ui.label(RichText::new("•").color(GREEN)); }
                ui.label(RichText::new(&self.status).size(11.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(10.0);
                    ui.label(RichText::new(format!("UI {:.2} ms  ·  {}", self.frame_ms, self.engine)).size(10.0).color(MUTED))
                        .on_hover_text("UI measures CPU time spent building the previous frame, not display FPS or GPU time.");
                });
            });
        });
    }

    fn inspector(&mut self, ctx: &egui::Context) {
        if !self.inspector {
            return;
        }
        let edit_table = self.staged_table().unwrap_or_default().to_owned();
        let edit_columns = self.edit_columns().to_vec();
        let mut finish = false;
        let mut start_edit = None;
        let mut open_json = None;
        let mut open_date = None;
        let mut stage_constant = false;
        let compact = ctx.content_rect().width() < 720.0;
        let id = egui::Id::new((ctx.viewport_id(), if compact { "compact-inspector" } else { "inspector" }));
        crate::pane_sizes::restore(ctx, id, self.prefs.pane_sizes.inspector, 240.0, 0);
        let width = ctx.available_rect().width();
        egui::SidePanel::right(id)
            .resizable(!compact)
            .default_width(if compact { width } else { 240.0 })
            .width_range(if compact { width..=width } else { 190.0..=420.0 })
            .show(ctx, |ui| {
                if self.dialog_owns_workspace_shortcuts() {
                    #[cfg(unix)]
                    if self.matrix_interaction_locked() { ui.visuals_mut().disabled_alpha=0.82; }
                    ui.disable();
                }
                ui.set_min_width(ui.available_width());
                ui.add_space(4.0);
                if self.view == View::Indexes {
                    ui.strong("Index inspector");
                    if let Some(index) = self.selected_index.and_then(|i|self.indexes.get(i)) {
                        ui.label(&index.name);
                        ui.label(if index.unique { "Unique index" } else { "Non-unique index" });
                        ui.label(format!("Columns: {}",index.columns.join(", ")));
                        if index.ddl.is_empty() { ui.label("Defined by a table constraint. Edit the table constraint to change this index."); }
                        else { if clipboard_button(ui).clicked() { ui.ctx().copy_text(index.ddl.clone()); } ui.code(&index.ddl); }
                    } else { ui.label("Select an index to inspect its definition."); }
                    return;
                }
                if self.view == View::Changes { ui.strong("Changes"); ui.label("Pending changes run only after you review and apply them."); return; }
                if self.view == View::Triggers { ui.strong("Triggers"); ui.label("Trigger definitions are shown in the workspace."); return; }
                if self.view == View::Structure {
                    self.column_inspector(ui);
                    return;
                }
                if self.view == View::Query && self.tabs[self.tab].result_pages.all_selected {
                    ui.strong(format!("All {} rows selected", self.tabs[self.tab].grid.row_count()));
                    ui.label("Copy includes every result row. Use Export for selections larger than the clipboard limit.");
                    return;
                }
                sidebar_search(ui, &mut self.field_search, "Search for field…");
                let search = self.field_search.to_lowercase();
                ui.add_space(3.0);
                if self.row_selection.rows.len() > 1 {
                    self.bulk_inspector(ui, &search);
                    return;
                }
                if let Some(id) = self.selected_insert() {
                    self.insert_inspector(ui, id);
                    return;
                }
                let grid = self.grid();
                if let Some((index, row)) =
                    self.selected.and_then(|i| grid.rows.get(i).map(|r| (i, r)))
                {

                    if row_is_deleted(&self.changes, edit_table.as_str(), row) { ui.colored_label(Color32::from_rgb(220, 90, 90), "Pending deletion · restore from the table toolbar"); }
                    ui.add_space(2.0);
                    compact_inspector_spacing(ui);
                    let visible: Vec<usize> = crate::search::Query::new(&search).ranked(grid.columns.iter().enumerate(), |(_, name)| (name.as_str(), ""))
                        .into_iter().map(|(index, _)| index).collect();
                    // Keep an active editor alive when scrolled out of view. Ordinary
                    // inspection only constructs the fields in the visible viewport.
                    let editing = self.edit.as_ref().is_some_and(|edit| edit.inspector);
                    let mut render_fields = |ui: &mut egui::Ui, range: std::ops::Range<usize>| {
                        for position in range {
                            let column_index = visible[position];
                            let name = &grid.columns[column_index];
                            let original_value = &row[column_index];
                            ui.push_id(name, |ui| {
                            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 44.0),
                                egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.set_min_height(44.0);
                            let staged = if self.staged_table().is_some() {
                                self.changes.iter().find_map(|change| match change {
                                    Change::Cell {
                                        table,
                                        column,
                                        original,
                                        value, original_columns,
                                    } if original_columns.as_ref().is_none_or(|names| names == &grid.columns) && table == edit_table.as_str()
                                        && column == name
                                        && original == row =>
                                    {
                                        Some(value)
                                    }
                                    _ => None,
                                })
                            } else {
                                None
                            };
                            let value = staged.unwrap_or(original_value);
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(RichText::new(name).size(11.0).color(ui.visuals().weak_text_color())).truncate()).on_hover_text(name);
                                if self.view == View::Data
                                    && let Some(column) =
                                        edit_columns.as_slice().iter().find(|c| c.name == *name)
                                {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.add(egui::Label::new(
                                            RichText::new(inspector_column_type(column)).size(10.0).color(ui.visuals().weak_text_color()),
                                        ).truncate()).on_hover_text(if column.generated { "Generated by the database · read-only" } else { &column.data_type });
                                    });
                                }
                            });
                            let writable = self.can_edit_rows()
                                && !row_is_deleted(&self.changes, edit_table.as_str(), row)
                                && edit_columns.as_slice().iter().any(|c| c.name == *name && !c.generated)
                                && !matches!(value, Value::Blob(_))
                                && !matches!(value, Value::Text(t) if t.len() > 65536);
                            let text = db::preview(value, 4096);
                            egui::Frame::new()
                                .fill(if staged.is_some() { pending_fill(ui) } else { ui.visuals().extreme_bg_color })
                                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                                .corner_radius(4.0)
                                .inner_margin(1.0)
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 22.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.add_enabled_ui(writable, |ui| {
                                            ui.push_id(("field-actions", name), |ui| {
                                                field_value_menu(ui, |ui| {
                                                    let nullable = edit_columns.as_slice().iter().any(|c| c.name == *name && !c.not_null);
                                                    let mut kind = None;
                                                    if ui.add_enabled(nullable, egui::Button::new("Set NULL")).clicked() { kind = Some((0, String::new())); }
                                                    if ui.button("Set empty text").clicked() { kind = Some((3, String::new())); }
                                                    if let Some(date) = edit_columns.as_slice().iter().find(|c| c.name == *name).and_then(|c| crate::date_picker::kind(&c.data_type))
                                                        && ui.button(now_label(date)).clicked()
                                                    {
                                                        kind = Some((3, crate::date_picker::now_text(date)));
                                                    }
                                                    if let Some((kind, text)) = kind {
                                                        start_edit = Some(CellEdit { bulk_rows: Vec::new(), bulk_changed: false, undo_initialized: false, insert_id: None, advance: 0, table: edit_table.clone(), row: row.clone(), original_value: original_value.clone(), column: name.clone(), text, kind, focus: false, inspector: true });
                                                        stage_constant = true;
                                                        ui.close();
                                                    }
                                                }).on_hover_text("Set field value");
                                            });
                                        });
                                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {

                                        if ui.push_id(("copy-field", &self.browse.table, self.view == View::Query, self.tab, index, name), clipboard_button).inner.clicked() {
                                            ui.ctx().copy_text(db::clipboard_text(value));
                                        }
                                        let json_typed = edit_columns.iter().find(|c| c.name == *name).is_some_and(|c| crate::json_editor::is_json_type(&c.data_type));
                                        if (json_typed || matches!(value, Value::Text(text) if crate::json_editor::looks_like_json(text)))
                                            && ui.small_button("{ }").on_hover_text(if writable { "Edit JSON" } else { "View JSON" }).clicked()
                                        {
                                            open_json = Some((index, column_index));
                                        }
                                        if writable && edit_columns.iter().find(|c| c.name == *name).is_some_and(|c| crate::date_picker::kind(&c.data_type).is_some())
                                            && crate::icons::button(ui, "calendar", egui::vec2(20.0, 20.0), false).on_hover_text("Choose from calendar").clicked()
                                        {
                                            open_date = Some((index, column_index));
                                        }
                                        if self.edit.as_ref().is_some_and(|e| e.inspector && e.table == edit_table.as_str() && e.column == *name && e.row == *row) {
                                            finish |= inline_value(ui, &mut self.edit);
                                        } else if writable {
                                            // Render the real input before focus, using the same ID as
                                            // the retained draft so the first click places the caret.
                                            let mut draft = Some(CellEdit { bulk_rows: Vec::new(), bulk_changed: false, undo_initialized: false, insert_id: None, advance: 0, table: edit_table.clone(), row: row.clone(), original_value: original_value.clone(), column: name.clone(), text: if matches!(value, Value::Null) { String::new() } else { db::display(value) }, kind: match value { Value::Null => 0, Value::Integer(_) => 1, Value::Real(_) => 2, _ => 3 }, focus: false, inspector: true });
                                            let id = cell_edit_id(ui, draft.as_ref().unwrap());
                                            inline_value(ui, &mut draft);
                                            if ui.memory(|memory| memory.has_focus(id)) || draft.as_ref().is_some_and(|draft| draft.bulk_changed) {
                                                start_edit = draft;
                                            }
                                        } else {
                                            inspector_value_preview(ui, text.as_ref(), matches!(value, Value::Null)).on_hover_text(text.as_ref());
                                        }
                                });
                                    });
                                });
                            ui.add_space(1.0);
                            });
                            });
                        }
                    };
                    if editing {
                        egui::ScrollArea::vertical().id_salt(("field-list", &search)).show(ui, |ui| render_fields(ui, 0..visible.len()));
                    } else {
                        egui::ScrollArea::vertical().id_salt(("field-list", &search)).show_rows(ui, 44.0, visible.len(), render_fields);
                    }
                } else {
                    let empty = ui.available_rect_before_wrap();
                    ui.painter().text(
                        egui::pos2(empty.center().x, empty.top() + empty.height() * 0.72),
                        egui::Align2::CENTER_CENTER,
                        "No row selected",
                        egui::FontId::proportional(15.0),
                        ui.visuals().weak_text_color(),
                    );
                }
            });
        if !compact { self.shared_preferences_dirty |=
            crate::pane_sizes::record_drag(ctx, id, &mut self.prefs.pane_sizes.inspector, 0); }
        if finish {
            self.finish_cell_edit();
        }
        if let Some((row, column)) = open_json {
            self.open_json_editor(row, column);
        } else if let Some((row, column)) = open_date {
            self.open_date_picker(row, column);
        } else if start_edit.is_some() && self.finish_cell_edit() {
            self.edit = start_edit;
            if stage_constant {
                self.finish_cell_edit();
            }
        }
    }

    fn workspace(&mut self, ctx: &egui::Context) {
        self.remember_table_tab();
        let schema_editable = self.supports_schema_changes();
        let dialog_open = self.dialog_owns_workspace_shortcuts();
        if self.view != View::Data || dialog_open { self.focus_page_grid = false; }
        egui::CentralPanel::default().frame(egui::Frame::central_panel(&ctx.style()).inner_margin(0)).show(ctx, |ui| {
            if dialog_open {
                #[cfg(unix)]
                if self.matrix_interaction_locked() { ui.visuals_mut().disabled_alpha=0.82; }
                ui.disable();
            }
            self.activity_panel(ui);
            let mut close = None;
            let active = (self.view == View::Query, if self.view == View::Query { self.tabs[self.tab].id } else { self.active_table_tab.unwrap_or(0) });
            let visible_tab_id = egui::Id::new((ctx.viewport_id(), "visible-workspace-tab"));
            let reveal_active = ui.ctx().data_mut(|data| {
                let id = visible_tab_id;
                let previous = data.get_temp::<(bool, u64)>(id);
                data.insert_temp(id, active);
                previous != Some(active)
            });
            let tab_fill = if crate::solarized::is_active(ui.visuals()) { ui.visuals().faint_bg_color } else if ui.visuals().dark_mode { Color32::from_rgb(48, 48, 48) } else { Color32::from_rgb(226, 228, 231) };
            egui::Frame::new().fill(tab_fill).inner_margin(egui::Margin::symmetric(4, 4)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let tab_count = self.tabs.iter().filter(|tab| tab.open).count() + self.table_tabs.len();
            let tab_width = workspace_tab_width(ui.available_width(), tab_count, ui.spacing().item_spacing.x);
            egui::ScrollArea::horizontal()
                .id_salt("workspace-tabs")
                // Never animate a scrollbar into the strip: its height moves
                // the entire workspace below it when tabs barely overflow.
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let table_tabs = self.table_tabs.clone();
                        for table in table_tabs {
                            let active = self.view != View::Query && self.active_table_tab == Some(table.id);
                            let (response, closed) = workspace_tab(ui, tab_width, &table.title, active, self.pending.is_none(), !table.kept);
                            if reveal_active && active { ui.scroll_to_rect(response.rect, None); }
                            if closed || response.clicked_by(egui::PointerButton::Middle) {
                                self.close_table_tab_id(table.id);
                            } else if same_target_double_click(&response, egui::Id::new(("table-tab", table.id))) {
                                if let Some(tab) = self.table_tabs.iter_mut().find(|tab| tab.id == table.id) { tab.kept = true; }
                            } else if response.clicked() {
                                self.activate_table_tab_id(table.id);
                            }
                        }
                        for index in 0..self.tabs.len() {
                            if !self.tabs[index].open {
                                continue;
                            }
                            let (response, closed) = workspace_tab(
                                ui,
                                tab_width,
                                &format!("{}{}", if self.tabs[index].dirty { "• " } else { "" }, self.tabs[index].source_name.clone().unwrap_or_else(|| format!("SQL Query {}", index + 1))),
                                self.view == View::Query && self.tab == index,
                                self.pending.is_none(),
                                false,
                            );
                            if reveal_active && self.view == View::Query && self.tab == index {
                                ui.scroll_to_rect(response.rect, None);
                            }
                            if closed || response.clicked_by(egui::PointerButton::Middle) {
                                close = Some(index);
                            } else if response.clicked() {
                                self.activate_query(index);
                            }
                        }
                        if ui.add(crate::icons::widget("plus")).on_hover_text("New query tab").clicked() {
                            self.new_tab();
                        }
                    });
                });
            });
            // The grid header starts directly at the tab strip's bottom edge.
            ui.add_space(-ui.spacing().item_spacing.y);
            if let Some(index) = close {
                self.close_tab(index);
            }
            if self.view == View::Query {
                let has_results = !self.tabs[self.tab].results.is_empty()
                    || self.tabs[self.tab].result_error.is_some()
                    || matches!(self.pending, Some(Pending::Query(index)) if index == self.tab);
                if !has_results {
                    self.query_editor(ui);
                    return;
                }
                let max_height = (ui.available_height() - 140.0).max(120.0);
                let editor_id = egui::Id::new((ctx.viewport_id(), "query-editor-pane"));
                crate::pane_sizes::restore(ctx, editor_id, self.prefs.pane_sizes.query_editor, 260.0, 1);
                egui::TopBottomPanel::top(editor_id)
                    .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin {
                        bottom: 4,
                        ..Default::default()
                    }))
                    .resizable(true)
                    .default_height(260.0)
                    .height_range(120.0..=max_height)
                    .show_inside(ui, |ui| {
                        ui.set_min_height(ui.available_height());
                        self.query_editor(ui);
                    });
                self.shared_preferences_dirty |= crate::pane_sizes::record_drag(ctx, editor_id, &mut self.prefs.pane_sizes.query_editor, 1);
            }
            if self.view != View::Query {
                let grid = self.grid();
                let selected_count = self.row_selection.rows.len().max(usize::from(self.selected.is_some()));
                let page_range = if grid.fetching { format!("{} rows received · fetching…", grid.row_count()) } else if self.view == View::Data && self.selected.is_some_and(|index| index >= grid.rows.len()) {
                    "New row · pending save".to_owned()
                } else {
                    table_status_label(self.browse.offset, &grid, selected_count)
                };
                let control_geometry = table_control_geometry(ui, self.view, &page_range);
                egui::TopBottomPanel::bottom(egui::Id::new((ctx.viewport_id(), "table-view-controls")))
                    .exact_height(control_geometry.height)
                    .show_inside(ui, |ui| {
                        let origin = ui.available_rect_before_wrap().min.to_vec2() + egui::vec2(0.0, 7.0);
                        rounded_action_buttons(ui);
                        ui.spacing_mut().interact_size.y = 28.0;
                        ui.spacing_mut().button_padding = egui::vec2(6.0, 5.0);
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.scope_builder(egui::UiBuilder::new().max_rect(control_geometry.left.translate(origin)), |ui| {
                          ui.horizontal_wrapped(|ui| {
                            let mut requested_view = self.view;
                            table_view_switch(ui, &mut requested_view);
                            self.change_table_view(requested_view);
                            if self.view == View::Data && ui
                                    .add_enabled(self.can_insert(), crate::icons::widget("plus"))
                                    .on_hover_text(format!("Add row · {}", crate::icons::shortcut(ui.ctx(), false, "I")))
                                    .clicked()
                                {
                                    self.add_insert();
                            }
                            if self.view == View::Structure
                                && ui
                                    .add_enabled(schema_editable && !self.safe && self.pending.is_none(), egui::Button::new("Modify table…"))
                                    .clicked()
                            {
                                self.open_modify_table(self.browse.table.clone());
                            }
                            if self.view == View::Structure
                                && ui
                                    .add_enabled(
                                        schema_editable && !self.safe && self.pending.is_none(),
                                        egui::Button::new("+ Column"),
                                    )
                                    .clicked()
                            {
                                self.add_column = Some(ColumnDraft {
                                    table: self.browse.table.clone(),
                                    name: String::new(),
                                    data_type: "TEXT".into(),
                                    not_null: false,
                                    default_kind: 0,
                                    default_text: String::new(),
                                    error: None,
                                });
                            }

                          });
                        });
                        if self.view == View::Data {
                            let center_rect = control_geometry.center.translate(origin);
                            ui.painter().with_clip_rect(center_rect).text(center_rect.center(), egui::Align2::CENTER_CENTER, &page_range, egui::FontId::proportional(12.0), ui.visuals().weak_text_color());
                        }
                        ui.scope_builder(egui::UiBuilder::new().max_rect(control_geometry.right.translate(origin)).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
                                    let grid = self.grid();
                                    if self.view == View::Data {
                                        if ui
                                            .add_enabled(
                                                self.pending.is_none()
                                                    && grid.truncated
                                                    && grid.rows.len() == self.browse.page_size(),
                                                navigation_button(true),
                                            )
                                            .clicked()
                                        {
                                            self.change_table_page(true);
                                        }
                                        let settings = ui.add(pagination_button()).on_hover_text("Pagination · limit and offset");
                                        let draft_id = settings.id.with("draft");
                                        if settings.clicked() { ui.ctx().data_mut(|data| data.insert_temp(draft_id, (self.browse.page_size().to_string(), self.browse.offset.to_string()))); }
                                        egui::Popup::menu(&settings).show(|ui| {
                                            let (mut limit_text, mut offset_text) = ui.ctx().data_mut(|data| data.get_temp::<(String, String)>(draft_id).unwrap_or_else(|| (self.browse.page_size().to_string(), self.browse.offset.to_string())));
                                            egui::Grid::new("pagination-fields").num_columns(2).show(ui, |ui| {
                                                ui.label("Limit"); ui.add(egui::TextEdit::singleline(&mut limit_text).desired_width(110.0)); ui.end_row();
                                                ui.label("Offset"); ui.add(egui::TextEdit::singleline(&mut offset_text).desired_width(110.0)); ui.end_row();
                                            });
                                            let limit = limit_text.parse::<usize>().ok().filter(|n| (1..=5000).contains(n));
                                            let offset = offset_text.parse::<usize>().ok().filter(|n| *n <= i64::MAX as usize);
                                            ui.ctx().data_mut(|data| data.insert_temp(draft_id, (limit_text, offset_text)));
                                            if limit.is_none() || offset.is_none() { ui.weak("Limit: 1–5,000. Offset: zero or greater."); }
                                            if ui.add_enabled(self.pending.is_none() && limit.is_some() && offset.is_some(), egui::Button::new("Go").min_size(egui::vec2(160.0, 28.0))).clicked() && self.finish_cell_edit() {
                                                let limit = limit.unwrap(); self.browse.limit = limit; self.browse.offset = offset.unwrap();
                                                self.prefs.page_size = limit; self.shared_preferences_dirty = true;
                                                self.refresh(); ui.close();
                                            }
                                        });
                                        if ui
                                            .add_enabled(
                                                self.pending.is_none() && self.browse.offset > 0,
                                                navigation_button(false),
                                            )
                                            .clicked()
                                        {
                                            self.change_table_page(false);
                                        }

                                    }
                                    ui.menu_button("Import / Export", |ui| {
                                        if ui.add_enabled(self.pending.is_none(), egui::Button::new("Import CSV file…")).clicked() {
                                            self.preview_csv_dialog(ctx);
                                            ui.close();
                                        }
                                        ui.separator();
                                        if ui.add_enabled(self.pending.is_none(), egui::Button::new("Loaded rows as CSV…")).clicked() {
                                            self.file_dialog(ctx, true);
                                            ui.close();
                                        }
                                        if ui.add_enabled(self.pending.is_none(), egui::Button::new("Loaded rows as JSON…"))
                                            .on_hover_text("JSON objects; binary values are byte arrays. Exports loaded rows only.").clicked() {
                                            self.json_export_dialog(ctx);
                                            ui.close();
                                        }
                                        if ui.add_enabled(self.supports_table_export() && self.view == View::Data && self.pending.is_none(), egui::Button::new("All matching rows as CSV…"))
                                            .on_hover_text("Export saved database values using the current filter and sort, across all pages")
                                            .clicked() {
                                            self.export_table_dialog(ctx, db::ExportFormat::Csv);
                                            ui.close();
                                        }
                                        if ui.add_enabled(self.supports_table_export() && self.view == View::Data && self.pending.is_none(), egui::Button::new("All matching rows as JSON…"))
                                            .on_hover_text("Stream saved database values using the current filter and sort, across all pages. Binary values are byte arrays.").clicked() {
                                            self.export_table_dialog(ctx, db::ExportFormat::Json);
                                            ui.close();
                                        }
                                    });
                                    if self.view == View::Data
                                        && ui
                                            .add(filter_button(
                                                self.filters_visible
                                                    || self.browse.filter_column.is_some() || self.browse.filters.iter().any(|f| f.enabled),
                                            ))
                                            .clicked()
                                    {
                                        self.filters_visible = !self.filters_visible;
                                        self.focus_filter = self.filters_visible;
                                    }
                        });
                    });
            }
            ui.set_clip_rect(ui.clip_rect().intersect(ui.available_rect_before_wrap()));
            if self.view == View::Changes {
                self.changes_view(ui);
                return;
            }
            if matches!(self.view, View::Indexes | View::Triggers) && self.table_loaded && !self.details_loaded {
                if self.pending.is_none() && !self.details_requested {
                    self.details_requested = true;
                    self.dispatch(Command::TableDetails(self.browse.table.clone()), Pending::Export);
                }
                egui::Frame::new().inner_margin(12).show(ui, |ui| {
                    if self.pending.is_some() {
                        ui.spinner();
                        ui.label("Loading table details…");
                    } else if ui.button("Retry loading table details").clicked() {
                        self.details_requested = false;
                    }
                });
                return;
            }
            if self.view == View::Indexes {
                self.index_view(ui);
                return;
            }
            if self.view == View::Triggers {
                egui::ScrollArea::vertical().id_salt(("trigger-list", self.active_table_tab))
                    .auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new().inner_margin(12).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if self.triggers.is_empty() {
                            ui.weak("No triggers for this table.");
                        }
                        for trigger in &self.triggers {
                            egui::Frame::new().fill(ui.visuals().faint_bg_color)
                                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                                .corner_radius(8).inner_margin(12).show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if trigger.metadata_error.is_none() && clipboard_button(ui).clicked() {
                                            ui.ctx().copy_text(trigger.ddl.clone());
                                        }
                                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                            schema_cell(ui, RichText::new(&trigger.name).strong());
                                        });
                                    });
                                });
                                ui.separator();
                                if let Some(error) = &trigger.metadata_error {
                                    ui.weak("Trigger definition unavailable").on_hover_text(error);
                                } else {
                                    egui::ScrollArea::both().id_salt(("trigger-definition", &trigger.name))
                                        .max_height(240.0).show(ui, |ui| {
                                        ui.add(egui::Label::new(RichText::new(&trigger.ddl).monospace())
                                            .wrap_mode(egui::TextWrapMode::Extend).selectable(true));
                                    });
                                }
                            });
                            ui.add_space(10.0);
                        }
                    });
                });
                return;
            }
            if self.view == View::Structure {
                self.structure(ui);
                return;
            }
            if self.view == View::Data && self.filters_visible {
                self.filters(ui);
            }
            if self.view == View::Query {
                self.query_result_footer(ui);
                let tab = &mut self.tabs[self.tab];
                let (focus, changed) = tab.result_pages.show(ui, &tab.grid);
                if changed { self.selected = None; self.row_selection.clear(); }
                if let Some((row, column)) = focus {
                    self.selected = self.row_selection.click(row, false, false, None);
                    self.row_selection.cell_column = column;
                    self.row_selection.pending_focus = Some(row);
                    self.row_selection.pending_cell_scroll = true;
                    self.tabs[self.tab].result_pages.pin_selection(self.selected, &self.row_selection.rows);
                }
                if self.tabs[self.tab].result_view == ResultView::Message {
                    self.query_result_message(ui);
                    return;
                }
                if self.tabs[self.tab].result_view == ResultView::Chart {
                    self.tabs[self.tab].result_pages.rendering = true;
                    let grid = self.grid();
                    self.tabs[self.tab].result_pages.rendering = false;
                    if grid.is_stored() { ui.label("Chart shows rows near the current scroll position. Search and export include all rows."); }
                    self.tabs[self.tab].chart.show(ui, &grid);
                    return;
                }
            }
            if self.view == View::Query {
                let grid = self.tabs[self.tab].grid.clone();
                let was_open = self.tabs[self.tab].result_search.open;
                if ui.is_enabled() && !grid.fetching && let Some((row, column)) = self.tabs[self.tab].result_search.show(ui, &grid)
                    && let Some((row, column)) = self.tabs[self.tab].result_pages.select(&grid, row, column, ui.ctx()) {
                    self.selected = self.row_selection.click(row, false, false, None);
                    self.row_selection.cell_column = column;
                    self.row_selection.pending_focus = Some(row);
                    self.row_selection.pending_cell_scroll = true;
                    self.tabs[self.tab].result_pages.pin_selection(self.selected, &self.row_selection.rows);
                }
                if was_open && !self.tabs[self.tab].result_search.open
                    && let Some(id) = self.tabs[self.tab].result_grid_focus {
                    ui.memory_mut(|m| m.request_focus(id));
                }
            }
            if self.view == View::Query && self.tabs[self.tab].grid.is_stored() && self.grid().rows.is_empty() {
                ui.weak(if self.tabs[self.tab].result_pages.is_loading() { "Loading result rows…" } else { "Result rows could not be loaded." });
                return;
            }
            self.data_grid(ui);
        });
    }

    fn query_result_footer(&mut self, ui: &mut egui::Ui) {
        let grid = self.tabs[self.tab].grid.clone();
        let failed_without_result = self.tabs[self.tab].selected_pin.is_none() && self.tabs[self.tab].results.is_empty() && self.tabs[self.tab].result_error.is_some();
        let count = if failed_without_result {
            String::new()
        } else if grid.columns.is_empty() {
            format!("{} {} affected", grid.affected, if grid.affected == 1 { "row" } else { "rows" })
        } else {
            format!("{}{} {}{}", grid.row_count(), if grid.truncated { "+" } else { "" }, if grid.row_count() == 1 && !grid.truncated {
                    "row"
                } else {
                    "rows"
                },
                if grid.is_stored() {
                    if self.tabs[self.tab].result_pages.all_selected {
                        " · all selected · read-only"
                    } else { " · read-only"
                    }
                } else {
                    ""
                })
        };
        let pending = self.tabs[self.tab].selected_pin.is_none() && matches!(self.pending, Some(Pending::Query(index)) if index == self.tab);
        let elapsed_ms = grid.elapsed.as_secs_f64() * 1000.0;
        let duration = if pending { "Running…".into() } else if failed_without_result { "Failed".into() } else if elapsed_ms < 10.0 { format!("{elapsed_ms:.1} ms") } else { format!("{elapsed_ms:.0} ms") };
        let frame = egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(8, 0));
        let geometry = query_result_control_geometry(ui.available_width() - 16.0);
        egui::TopBottomPanel::bottom(egui::Id::new((ui.ctx().viewport_id(), "query-result-controls")))
            .frame(frame)
            .exact_height(geometry.height)
            .show_inside(ui, |ui| {
                // Position controls within the panel content, excluding its margins.
                let geometry = query_result_control_geometry(ui.available_width());
                let origin = ui.available_rect_before_wrap().min.to_vec2() + egui::vec2(0.0, 7.0);
                rounded_action_buttons(ui);
                ui.spacing_mut().interact_size.y = 28.0;
                ui.spacing_mut().button_padding = egui::vec2(8.0, 5.0);
                ui.scope_builder(egui::UiBuilder::new().max_rect(geometry.left.translate(origin)), |ui| {
                    ui.horizontal(|ui| {
                        query_result_view_switch(ui, &mut self.tabs[self.tab].result_view);
                        ui.label(RichText::new(duration).color(ui.visuals().weak_text_color()));
                    });
                });
                let edit_label = self.query_edit_target().filter(|target| !target.missing_key).map(|target| target.label.clone());
                ui.scope_builder(egui::UiBuilder::new().max_rect(geometry.center.translate(origin)), |ui| {
                    ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                        if let Some(table) = edit_label.filter(|_| !pending) {
                            let hint = if self.can_edit_rows() {
                                format!("Rows from {table} · double-click a cell to edit. Changes are reviewed as SQL before saving.")
                            } else if self.safe {
                                format!("Rows from {table} · turn off Safe mode to edit")
                            } else {
                                format!("Rows from {table}")
                            };
                            ui.label(RichText::new(format!("{count} · editable")).color(ui.visuals().weak_text_color()))
                                .on_hover_text(hint);
                        } else {
                            ui.label(RichText::new(if grid.fetching { format!("{} rows received · fetching…", grid.row_count()) } else if pending { String::new() } else { count }).color(ui.visuals().weak_text_color()))
                                .on_hover_text(if grid.truncated { "Browser preview limit reached (5,000 rows or 16 MiB); use the desktop app for complete disk-backed results." } else { "Rows in the selected result" });
                        }
                    });
                });
                ui.scope_builder(egui::UiBuilder::new().max_rect(geometry.right.translate(origin)), |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(self.pending.is_none() && !grid.columns.is_empty(), |ui| {
                            ui.menu_button("Export…", |ui| {
                                if ui.button(if grid.truncated { "Loaded rows as CSV…" } else { "All result rows as CSV…" }).clicked() { self.file_dialog(ui.ctx(), true); ui.close(); }
                                if ui.button(if grid.truncated { "Loaded rows as JSON…" } else { "All result rows as JSON…" }).on_hover_text(if grid.truncated { "JSON objects; binary values are byte arrays. Exports loaded rows only." } else { "JSON objects; binary values are byte arrays. Exports every result row." }).clicked() { self.json_export_dialog(ui.ctx()); ui.close(); }
                            });
                        });
                        if ui.add_enabled(!pending && !grid.columns.is_empty(), egui::Button::new("Share…"))
                            .on_hover_text(format!("Share query and results · {}", crate::icons::shortcut(ui.ctx(), true, "J"))).clicked() {
                            self.open_result_share(ui.ctx(), false, None);
                        }
                        if ui.add_enabled(!pending && !grid.columns.is_empty(), result_search_button())
                            .on_hover_text(format!("Find in all result rows · {} when results are focused", crate::icons::shortcut(ui.ctx(), false, "F"))).clicked() {
                            let tab = &mut self.tabs[self.tab];
                            tab.result_view = ResultView::Data;
                            tab.result_search.open = !tab.result_search.open;
                            tab.result_search.focus = tab.result_search.open;
                            if !tab.result_search.open { tab.result_search.cancel(); }
                            if !tab.result_search.open && let Some(id) = tab.result_grid_focus {
                                ui.memory_mut(|m| m.request_focus(id));
                            }
                        }
                        let pinned = self.tabs[self.tab].pins.find(&grid).is_some();
                        if ui.add_enabled(!pending && !grid.columns.is_empty(), result_pin_button(pinned))
                            .on_hover_text(if pinned { "Unpin this result" } else { "Pin this result across query runs" }).clicked() {
                            self.toggle_result_pin();
                        }
                    });
                });
            });
    }

    fn toggle_result_pin(&mut self) {
        if self.tabs[self.tab].grid.fetching { return; }
        let tab = &mut self.tabs[self.tab];
        if let Some(index) = tab.pins.find(&tab.grid) {
            tab.remove_pin(index);
        } else if let Err(error) = tab.pins.add(tab.grid.clone(), tab.result_index) {
            self.error = Some(error.into());
        }
        self.row_selection.clear();
        self.selected = None;
    }

    fn query_result_message(&self, ui: &mut egui::Ui) {
        let tab = &self.tabs[self.tab];
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    if tab.selected_pin.is_none()
                        && matches!(self.pending, Some(Pending::Query(index)) if index == self.tab)
                    {
                        ui.label("Running query…");
                        return;
                    }
                    if tab.results.is_empty() && tab.selected_pin.is_none() {
                        if let Some(error) = &tab.result_error {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(error).color(ui.visuals().error_fg_color),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        }
                        return;
                    }
                    ui.label(format!(
                        "Statement {} completed in {:.1} ms.",
                        tab.selected_pin
                            .map_or(tab.result_index, |index| tab.pins.items[index].statement)
                            + 1,
                        tab.grid.elapsed.as_secs_f64() * 1000.0
                    ));
                    ui.label(if tab.grid.columns.is_empty() {
                        format!(
                            "{} {} affected.",
                            tab.grid.affected,
                            if tab.grid.affected == 1 {
                                "row"
                            } else {
                                "rows"
                            }
                        )
                    } else {
                        format!(
                            "{} {} returned{}.",
                            tab.grid.row_count(),
                            if tab.grid.row_count() == 1 {
                                "row"
                            } else {
                                "rows"
                            },
                            if tab.grid.truncated {
                                "; result limit reached"
                            } else {
                                ""
                            }
                        )
                    });
                    if let Some(error) = &tab.result_error
                        && tab.selected_pin.is_none()
                    {
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(error).color(ui.visuals().error_fg_color),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    }
                });
        });
    }

    fn open_sql(&mut self) {
        if !self.tabs.iter().any(|tab| tab.open) { self.show_query(); }
        else if !self.closed_tabs.is_empty() { self.reopen_tab(); }
        else { self.new_tab(); }
    }

    fn show_query(&mut self) {
        if self.view != View::Query && self.defer_navigation(NavigationAction::ShowQuery) { return; }
        if !self.tabs.iter().any(|tab| tab.open) {
            if !self.window_recovery.is_empty() {
                self.tabs = std::mem::take(&mut self.window_recovery);
                for tab in &mut self.tabs { tab.open = true; }
                self.tab = 0;
            } else if self.tabs[self.tab].sql.is_empty() && self.tabs[self.tab].source_path.is_none()
                && let Some(tab) = self.closed_tabs.pop() {
                self.tabs = vec![tab];
                self.tab = 0;
            }
        }
        self.activate_query(self.tab);
    }

    fn workspace_tab_shortcuts(&mut self, ctx: &egui::Context) {
        #[cfg(unix)]
        if self.matrix_interaction_locked() || self.matrix_connector_open() { return; }
        if self.connections
            || self.review.is_some()
            || self.history
            || self.rename.is_some()
            || self.add_column.is_some()
            || self.alter_column.is_some()
            || self.index_draft.is_some()
            || self.new_table.is_some()
            || self.table_rename.is_some()
            || self.modify_table.is_some()
            || self.csv_preview.is_some()
            || self.csv_review.is_some()
            || self.sidebar_export.is_some()
            || self.result_share.is_some()
        {
            return;
        }
        let mut directions = Vec::new();
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                if let egui::Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                    && modifiers.command
                    && modifiers.shift
                    && !modifiers.alt
                    && !(modifiers.ctrl && modifiers.mac_cmd)
                {
                    let direction = match key {
                        egui::Key::OpenBracket => Some(false),
                        egui::Key::CloseBracket => Some(true),
                        _ => match physical_key {
                            Some(egui::Key::OpenBracket) => Some(false),
                            Some(egui::Key::CloseBracket) => Some(true),
                            _ => None,
                        },
                    };
                    if let Some(next) = direction {
                        directions.push(next);
                        return false;
                    }
                }
                true
            })
        });
        for next in directions {
            self.navigate_workspace_tab(next);
        }
    }

    fn navigate_workspace_tab(&mut self, next: bool) {
        self.remember_table_tab();
        // Table workspaces precede SQL editors, matching the visible strip.
        let mut visible: Vec<(bool, usize)> = (0..self.table_tabs.len()).map(|i| (false, i)).collect();
        visible.extend(self.tabs.iter().enumerate().filter(|(_, tab)| tab.open).map(|(i, _)| (true, i)));
        if visible.len() < 2 { return; }
        let active = if self.view == View::Query { Some((true, self.tab)) }
            else { self.table_tabs.iter().position(|tab| Some(tab.id) == self.active_table_tab).map(|i| (false, i)) };
        let target = match active.and_then(|active| visible.iter().position(|tab| *tab == active)) {
            Some(i) if next => (i + 1) % visible.len(),
            Some(i) => (i + visible.len() - 1) % visible.len(),
            None if next => 0,
            None => visible.len() - 1,
        };
        let (query, index) = visible[target];
        if query { self.activate_query(index); }
        else { self.activate_table_tab_id(self.table_tabs[index].id); }
    }

    fn activate_query(&mut self, index: usize) {
        if index >= self.tabs.len() { return; }
        if (self.view != View::Query || self.tab != index)
            && self.defer_navigation(NavigationAction::Query(index)) { return; }
        self.compact_panel = 0;
        if index >= self.tabs.len() || !self.finish_cell_edit() {
            return;
        }
        self.remember_table_tab();
        if self.view != View::Query || self.tab != index {
            self.row_selection.clear();
            self.selected = None;
        }
        self.tab = index;
        self.tabs[index].open = true;
        self.tabs[index].focus_editor = true;
        self.view = View::Query;
    }

    fn close_active_tab_or_window(&mut self, ctx: &egui::Context) {
        if self.view == View::Query && self.tabs.get(self.tab).is_some_and(|tab| tab.open) {
            self.close_tab(self.tab);
        } else if !self.browse.table.is_empty() {
            self.close_table_tab();
        } else if self.tabs.iter().any(|tab| tab.open) {
            // A retained editor can be open while the table workspace is empty.
            self.show_query();
            self.close_tab(self.tab);
        } else {
            // SessionWindows archives SQL drafts and removes only this viewport.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn close_table_tab(&mut self) {
        self.remember_table_tab();
        if let Some(id) = self.active_table_tab { self.close_table_tab_id(id); }
    }

    fn new_tab(&mut self) {
        if self.defer_navigation(NavigationAction::NewQuery) { return; }
        if !self.finish_cell_edit() {
            return;
        }
        // A closed last tab remains here for Cmd+E. Preserve its draft in the
        // reopen stack before replacing that retained slot with a new editor.
        let mut retained = Vec::with_capacity(self.tabs.len());
        for mut tab in self.tabs.drain(..) {
            if tab.open {
                retained.push(tab);
            } else {
                tab.grid = Arc::default();
                tab.result_pages = Default::default();
                tab.results.clear();
                tab.chart = Default::default();
                tab.result_search.cancel();
                tab.formatter = Default::default();
                tab.pins.clear();
                tab.selected_pin = None;
                if !tab.sql.trim().is_empty() || tab.source_path.is_some() {
                    self.closed_tabs.push(tab);
                }
            }
        }
        self.tabs = retained;
        self.trim_closed_tabs();
        self.tabs.push(QueryTab::new(String::new()));
        self.tab = self.tabs.len() - 1;
        self.show_query();
        self.row_selection.clear();
        self.selected = None;
    }

    fn trim_closed_tabs(&mut self) {
        let scratchpad = self.scratchpad().map(|tab| tab.id);
        while self.closed_tabs.len() > 20 {
            let index = self.closed_tabs.iter().position(|tab| Some(tab.id) != scratchpad).unwrap();
            self.closed_tabs.remove(index);
        }
    }

    fn close_tab(&mut self, index: usize) {
        if self.pending.is_some() {
            return;
        }
        if index >= self.tabs.len() || !self.tabs[index].open {
            return;
        }
        let closes_active = self.view == View::Query && index == self.tab;
        if closes_active && !self.finish_cell_edit() {
            return;
        }
        if self.tabs.len() == 1 {
            // Keep the last editor draft available to Cmd+E, as TablePlus does.
            self.tabs[0].pins.clear();
            self.tabs[0].selected_pin = None;
            self.tabs[0].grid = Arc::default();
            self.tabs[0].result_pages = Default::default();
            self.tabs[0].results.clear();
            self.tabs[0].chart = Default::default();
            self.tabs[0].result_search.cancel();
            self.tabs[0].formatter = Default::default();
            self.tabs[0].open = false;
            self.view = View::Data;
        } else {
            let mut tab = self.tabs.remove(index);
            tab.open = false;
            tab.grid = Arc::default();
            tab.result_pages = Default::default();
            tab.results.clear();
            tab.chart = Default::default();
            tab.result_search.cancel();
            tab.formatter = Default::default();
            tab.pins.clear();
            tab.selected_pin = None;
            self.closed_tabs.push(tab);
            self.trim_closed_tabs();
            if index < self.tab {
                self.tab -= 1;
            }
            self.tab = self.tab.min(self.tabs.len() - 1);
        }
        if closes_active {
            self.row_selection.clear();
            self.selected = None;
            if self.view == View::Query {
                self.tabs[self.tab].focus_editor = true;
            }
        }
    }

    fn reopen_tab(&mut self) {
        if self.tabs.len() == 1 && !self.tabs[0].open
            && (!self.tabs[0].sql.trim().is_empty() || self.tabs[0].source_path.is_some()
                || (self.closed_tabs.is_empty() && self.window_recovery.is_empty())) {
            self.show_query();
            return;
        }
        if let Some(tab) = self
            .closed_tabs
            .pop()
            .or_else(|| self.window_recovery.pop())
        {
            self.tabs.push(tab);
            self.tab = self.tabs.len() - 1;
            self.show_query();
        }
    }

    fn query_editor(&mut self, ui: &mut egui::Ui) {
        let tab = &mut self.tabs[self.tab];
        if let Some(message) = tab.formatter.status.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(message).color(ui.visuals().warn_fg_color));
                if ui.small_button("Dismiss").clicked() { tab.formatter.status = None; }
            });
        }
        tab.completion.prepare_input(ui.ctx());
        if let Some(items) = self.language.update(
            ui.ctx(),
            &self.engine,
            &self.objects,
            tab.id,
            &tab.sql,
            tab.cursor.start,
        ) && tab.cursor.is_empty()
        {
            tab.completion
                .receive_server(&tab.sql, tab.cursor.start, &items);
        }
        let search_action = {
            let tab = &mut self.tabs[self.tab];
            let was_open = tab.search.open;
            let action = ui
                .push_id(("query-find", tab.id), |ui| {
                    if ui.is_enabled() {
                        tab.search.show(ui, &tab.sql)
                    } else {
                        None
                    }
                })
                .inner;
            if was_open && !tab.search.open {
                tab.focus_editor = true;
            }
            action
        };
        // Reserve every control below the viewport. Under-reserving causes the
        // resizable panel to grow each frame after result tabs appear.
        let has_result_tabs = self.tabs[self.tab].results.len() > 1 || !self.tabs[self.tab].pins.items.is_empty();
        let compact_footer = ui.available_width() < 600.0;
        let footer_height = 4.0 + 28.0 + ui.spacing().item_spacing.y
            + if compact_footer { 28.0 + ui.spacing().item_spacing.y } else { 0.0 }
            + if has_result_tabs { 4.0 + query_result_tabs::STRIP_HEIGHT + ui.spacing().item_spacing.y } else { 0.0 };
        let editor_height = (ui.available_height() - footer_height).max(0.0);
        let line_index = crate::editor::line_index(ui.ctx(), &self.tabs[self.tab].sql);
        let digits = line_index.line_count().to_string().len().max(2);
        let gutter_width = digits as f32 * 8.0 + 16.0;
        let mut active_caret = self.tabs[self.tab].cursor.start;
        let mut text_left = ui.cursor().left();
        let editor_background = if crate::solarized::is_active(ui.visuals()) {
            ui.visuals().extreme_bg_color
        } else if ui.visuals().dark_mode {
            Color32::from_gray(30)
        } else {
            Color32::from_gray(250)
        };
        let editor_rect = egui::Rect::from_min_size(
            ui.cursor().min,
            egui::vec2(ui.available_width(), editor_height),
        );
        ui.painter()
            .rect_filled(editor_rect, 0.0, editor_background);
        ui.horizontal_top(|ui| {
            let (gutter, _) = ui.allocate_exact_size(
                egui::vec2(gutter_width, editor_height),
                egui::Sense::hover(),
            );
            let scrolled = egui::ScrollArea::vertical()
                .id_salt(("sql-editor-scroll", self.tabs[self.tab].id))
                .max_height(editor_height)
                .auto_shrink([false, false])
                .min_scrolled_height(0.0)
                .show(ui, |ui| {
                    let tab = &mut self.tabs[self.tab];
                    egui::Frame::new()
                        .fill(editor_background)
                        .corner_radius(3.0)
                        .show(ui, |ui| {
                            crate::editor::selection_style(ui.visuals_mut());
                            let slot = ui.painter().add(egui::Shape::Noop);
                            let editor_id =
                                ui.make_persistent_id(egui::Id::new(("query-editor", tab.id)));
                            #[cfg(unix)]
                            matrix_edit::sync_editor(&mut self.matrix, tab, ui.ctx(), editor_id);
                            if ui.is_enabled()
                                && ui.memory(|m| m.has_focus(editor_id))
                                && ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::I)
                                })
                            {
                                tab.formatter.start(
                                    ui.ctx(),
                                    &tab.sql,
                                    tab.cursor.clone(),
                                    self.session_dialect.unwrap_or_else(|| {
                                        crate::sql::Dialect::for_engine(&self.engine)
                                    }),
                                );
                            }
                            if ui.is_enabled()
                                && ui.memory(|m| m.has_focus(editor_id))
                                && ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::Slash)
                                })
                            {
                                let dialect = self.session_dialect.unwrap_or_else(|| {
                                    crate::sql::Dialect::for_engine(&self.engine)
                                });
                                let mut state = egui::TextEdit::load_state(ui.ctx(), editor_id)
                                    .unwrap_or_default();
                                toggle_line_comments(tab, dialect, &mut state);
                                state.store(ui.ctx(), editor_id);
                            }
                            let was_formatting = tab.formatter.busy();
                            if let Some(formatted) = tab.formatter.poll(&tab.sql) {
                                let mut state = egui::TextEdit::load_state(ui.ctx(), editor_id).unwrap_or_default();
                                apply_formatted_sql(tab, formatted, &mut state);
                                state.store(ui.ctx(), editor_id);
                            }
                            if was_formatting && !tab.formatter.busy() { ui.ctx().request_repaint(); }
                            let accepted = if ui.is_enabled() { tab.completion.before(ui.ctx(), editor_id) }
                                else { tab.completion.dismiss(); None };
                            if let Some(value) = accepted {
                                let mut state = egui::TextEdit::load_state(ui.ctx(), editor_id)
                                    .unwrap_or_default();
                                accept_completion(tab, &value, &mut state);
                                state.store(ui.ctx(), editor_id);
                            }
                            let pairing_dialect = self
                                .session_dialect
                                .unwrap_or_else(|| crate::sql::Dialect::for_engine(&self.engine));
                            let pair_parentheses = |prefix: &str| {
                                crate::editor::parentheses_allowed(prefix, pairing_dialect)
                            };
                            let mut output = TextEdit::multiline(&mut tab.sql)
                                .frame(false)
                                .id_salt(("query-editor", tab.id))
                                .font(egui::TextStyle::Monospace)
                                .code_editor()
                                .auto_indent(true)
                                .parenthesis_pairing(&pair_parentheses)
                                .layouter(&mut crate::editor::editor_layout)
                                .desired_rows(1)
                                .min_size(egui::vec2(0.0, editor_height))
                                .vertical_align(egui::Align::Min)
                                .desired_width(f32::INFINITY)
                                .lock_focus(true)
                                .show(ui);
                            if tab.search.scroll {
                                let rect = output
                                    .galley
                                    .pos_from_cursor(egui::text::CCursor::new(tab.cursor.start))
                                    .translate(output.galley_pos.to_vec2());
                                ui.scroll_to_rect(rect, Some(egui::Align::Center));
                                tab.search.scroll = false;
                            }
                            if let Some(cursor) = output.cursor_range {
                                tab.cursor = cursor.as_sorted_char_range();
                            }
                            let explicit_completion = output.response.has_focus()
                                && ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::CTRL, egui::Key::Space)
                                });
                            tab.completion.cursor_changed(tab.cursor.clone());
                            if output.response.changed() {
                                tab.refresh_dirty();
                            }
                            let typed = ui.input(|i| {
                                i.events.iter().any(|event| {
                                    matches!(
                                        event,
                                        egui::Event::Text(_)
                                            | egui::Event::Paste(_)
                                            | egui::Event::Ime(egui::ImeEvent::Commit(_))
                                    )
                                })
                            });
                            if output.response.changed() && !typed {
                                tab.completion.dismiss();
                            }
                            if (output.response.changed() && typed && tab.cursor.is_empty()) || explicit_completion {
                                if explicit_completion {
                                    self.language.request_again();
                                    ui.ctx().request_repaint();
                                }
                                tab.completion.refresh(
                                    &tab.sql,
                                    tab.cursor.start,
                                    &self.objects,
                                    &self.columns,
                                    explicit_completion,
                                    self.session_dialect.unwrap_or_else(|| {
                                        crate::sql::Dialect::for_engine(&self.engine)
                                    }),
                                );
                            }
                            if output.response.has_focus()
                                || tab.completion.pointer_over_menu(ui.ctx())
                            {
                                let caret_rect = output
                                    .galley
                                    .pos_from_cursor(egui::text::CCursor::new(tab.cursor.start))
                                    .translate(output.galley_pos.to_vec2());
                                if let Some(value) = tab.completion.menu(
                                    ui.ctx(),
                                    editor_id,
                                    caret_rect.left_bottom(),
                                ) {
                                    accept_completion(tab, &value, &mut output.state);
                                    output.state.clone().store(ui.ctx(), editor_id);
                                    tab.focus_editor = true;
                                }
                            } else {
                                tab.completion.dismiss();
                            }
                            crate::editor::paint_execution_target(
                                ui,
                                slot,
                                &output,
                                &tab.sql,
                                tab.cursor.clone(),
                                self.session_dialect.unwrap_or_else(|| {
                                    crate::sql::Dialect::for_engine(&self.engine)
                                }),
                            );
                            #[cfg(unix)]
                            matrix_edit::paint_edit(&self.matrix, tab, ui, &output);
                            if let Some(range) = &tab.error_highlight {
                                crate::editor::paint_query_error(ui, &output, range.clone());
                            }
                            if tab.focus_editor && ui.is_enabled() {
                                output.response.request_focus();
                                tab.focus_editor = false;
                            }
                            if let Some(action) = search_action
                                && let Ok(matcher) = tab.search.matcher(ui.ctx())
                            {
                                let before_cursor = egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(tab.cursor.start),
                                    egui::text::CCursor::new(tab.cursor.end),
                                );
                                let mut undoer = output.state.undoer();
                                if matches!(
                                    action,
                                    crate::find::Action::Replace | crate::find::Action::All
                                ) {
                                    undoer.add_undo(&(before_cursor, tab.sql.clone()));
                                }
                                let next = match action {
                                    crate::find::Action::Next | crate::find::Action::Previous => {
                                        crate::find::locate(
                                            &tab.sql,
                                            &matcher,
                                            tab.cursor.clone(),
                                            matches!(action, crate::find::Action::Previous),
                                        )
                                    }
                                    crate::find::Action::Replace | crate::find::Action::All => {
                                        Some(crate::find::replace(
                                            &mut tab.sql,
                                            &matcher,
                                            &tab.search.replacement,
                                            tab.cursor.clone(),
                                            matches!(action, crate::find::Action::All),
                                        ))
                                    }
                                };
                                if let Some(next) = next {
                                    let range = egui::text::CCursorRange::two(
                                        egui::text::CCursor::new(next.start),
                                        egui::text::CCursor::new(next.end),
                                    );
                                    tab.cursor = next;
                                    output.state.cursor.set_char_range(Some(range));
                                    if matches!(
                                        action,
                                        crate::find::Action::Replace | crate::find::Action::All
                                    ) {
                                        tab.refresh_dirty();
                                        undoer.add_undo(&(range, tab.sql.clone()));
                                        output.state.set_undoer(undoer);
                                    }
                                    output.state.clone().store(ui.ctx(), output.response.id);
                                    tab.search.scroll = true;
                                    tab.focus_editor = true;
                                    ui.ctx().request_repaint();
                                }
                            }
                            output
                        })
                        .inner
                });
            let current = crate::editor::line_index(ui.ctx(), &self.tabs[self.tab].sql);
            let caret = scrolled
                .inner
                .cursor_range
                .map(|r| r.primary.index)
                .unwrap_or(self.tabs[self.tab].cursor.start);
            active_caret = caret;
            text_left = scrolled.inner.galley_pos.x;
            crate::editor::paint_line_numbers(
                ui,
                gutter,
                &scrolled.inner,
                current.line_column(caret).0,
            );
        });
        ui.add_space(4.0);
        let current = crate::editor::line_index(ui.ctx(), &self.tabs[self.tab].sql);
        let (line, column) = current.line_column(active_caret);
        let cursor_status = |ui: &mut egui::Ui, status: &str| {
            ui.add_space((text_left - ui.cursor().left()).max(0.0));
            ui.add(egui::Label::new(RichText::new(format!("Line {line}, column {column}"))
                .size(11.0).color(ui.visuals().weak_text_color())).truncate())
                .on_hover_text(status);
        };
        if compact_footer {
            ui.horizontal(|ui| { ui.set_height(28.0); cursor_status(ui, &self.language.status); });
        }
        let run_enabled = self.pending.is_none();
        #[cfg(unix)]
        let run_enabled = run_enabled && !self.matrix.as_ref().and_then(|b|b.edit.as_ref()).is_some_and(|e|e.streaming);
        ui.horizontal(|ui| {
            ui.set_height(28.0);
            if !compact_footer { cursor_status(ui, &self.language.status); }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                rounded_action_buttons(ui);
                ui.add_space(8.0);
                if self.pending.is_some() {
                    let cancelling = self.worker.cancellation_requested();
                    if ui.add_enabled(!cancelling, crate::icons::query_cancel_button(cancelling))
                        .on_hover_text(format!("Cancel database operation · {}", crate::icons::shortcut(ui.ctx(), false, ".")))
                        .clicked() {
                        self.request_query_cancel(ui.ctx());
                    }
                } else {
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let caret = ui
                            .scope(|ui| {
                                ui.spacing_mut().button_padding.x = 3.0;
                                let height = ui.text_style_height(&egui::TextStyle::Button)
                                    + 2.0 * ui.spacing().button_padding.y;
                                ui.add_enabled(
                                    run_enabled,
                                    egui::Button::image(
                                        egui::Image::new(egui::include_image!(
                                            "../assets/icons/lucide/chevron-down.svg"
                                        ))
                                        .fit_to_exact_size(egui::vec2(12.0, 12.0)),
                                    )
                                    .fill(BLUE)
                                    .min_size(egui::vec2(
                                        18.0,
                                        height.max(ui.spacing().interact_size.y),
                                    ))
                                    .corner_radius(
                                        egui::CornerRadius {
                                            nw: 0,
                                            sw: 0,
                                            ne: 5,
                                            se: 5,
                                        },
                                    ),
                                )
                            })
                            .inner;
                        caret.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                ui.is_enabled() && run_enabled,
                                "Run options",
                            )
                        });
                        ui.painter().line_segment(
                            [
                                caret.rect.left_top() + egui::vec2(0.0, 4.0),
                                caret.rect.left_bottom() - egui::vec2(0.0, 4.0),
                            ],
                            Stroke::new(1.0_f32, Color32::from_white_alpha(70)),
                        );
                        egui::Popup::menu(&caret)
                            .frame(egui::Frame::popup(ui.style()).inner_margin(4.0))
                            .show(|ui| {
                                ui.set_width(140.0);
                                ui.spacing_mut().interact_size.y = 20.0;
                                ui.spacing_mut().item_spacing.y = 1.0;
                                if ui
                                    .add_enabled(
                                        run_enabled,
                                        crate::icons::shortcut_menu_item("Run current", false, "Enter"),
                                    )
                                    .clicked()
                                {
                                    self.run_query(false);
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        run_enabled,
                                        crate::icons::shortcut_menu_item("Run all", true, "Enter"),
                                    )
                                    .clicked()
                                {
                                    self.run_query(true);
                                    ui.close();
                                }
                            });
                        caret.on_hover_text("Run options");
                        let widgets = &mut ui.visuals_mut().widgets;
                        for widget in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active, &mut widgets.noninteractive] {
                            widget.corner_radius = egui::CornerRadius { nw: 5, sw: 5, ne: 0, se: 0 };
                        }
                        if ui.add_enabled(run_enabled, crate::icons::query_run_button(
                            if self.tabs[self.tab].cursor.is_empty() { "Run current" } else { "Run selection" },
                            self.pending.is_some(), BLUE,
                        )).on_disabled_hover_text("Wait for running work, or finish or stop the AI edit before executing SQL.").clicked() {
                            self.run_query(false);
                        }
                    });
                }
                ui.menu_button("File", |ui| {
                    if ui
                        .add_enabled(self.pending.is_none(), egui::Button::new("Save SQL"))
                        .clicked()
                    {
                        self.save_query_file(ui.ctx(), false);
                        ui.close();
                    }
                    if ui
                        .add_enabled(self.pending.is_none(), egui::Button::new("Open SQL…"))
                        .clicked()
                    {
                        self.script_dialog(ui.ctx(), false);
                        ui.close();
                    }
                    if ui
                        .add_enabled(self.pending.is_none(), egui::Button::new("Save SQL As…"))
                        .clicked()
                    {
                        self.save_query_file(ui.ctx(), true);
                        ui.close();
                    }
                    #[cfg(target_arch = "wasm32")]
                    if ui.button("Download SQL copy").clicked() {
                        self.script_dialog(ui.ctx(), true); ui.close();
                    }
                });
                let tab = &mut self.tabs[self.tab];
                if ui.add_enabled(!tab.formatter.busy() && !tab.sql.trim().is_empty(),
                    crate::icons::shortcut_button(if tab.formatter.busy() { "Formatting…" } else { "Beautify" }, false, "I", None))
                    .on_hover_text(format!("Format selection, or the current query. Undo with {}.", crate::icons::shortcut(ui.ctx(), false, "Z")))
                    .clicked() {
                    tab.formatter.start(ui.ctx(), &tab.sql, tab.cursor.clone(), self.session_dialect.unwrap_or_else(|| crate::sql::Dialect::for_engine(&self.engine)));
                }
                if ui.add(crate::icons::shortcut_button("Save", false, "S", None)).on_hover_text(format!("Save named SQL query · {}", crate::icons::shortcut(ui.ctx(), false, "S"))).clicked() {
                    self.save_query_file(ui.ctx(), false);
                }
            });
        });
        if has_result_tabs {
            ui.add_space(4.0);
            self.query_result_tabs(ui);
        }
    }

    fn apply_filter_rules(&mut self, rules: Vec<db::filters::Filter>) {
        if self.pending.is_some() || self.browse.table.is_empty() || !self.finish_cell_edit() { return; }
        let dialect = self.session_dialect.unwrap_or_else(|| crate::sql::Dialect::for_engine(&self.engine));
        if let Err(error) = db::filters::predicate(&rules, &self.columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>(), dialect) {
            self.error = Some(error); return;
        }
        self.browse.filters = rules;
        self.browse.filter_column = None;
        self.browse.filter.clear();
        self.browse.offset = 0;
        self.refresh();
    }

    fn remove_filter_rule(&mut self, index: usize) {
        if self.pending.is_some() || !self.finish_cell_edit() { return; }
        if self.filter_rules.len() == 1 {
            // Clear through the normal edit guard before discarding the draft.
            self.apply_filter_rules(Vec::new());
            if !self.browse.filters.is_empty() || self.browse.filter_column.is_some() || self.edit.is_some() {
                return;
            }
            self.filters_visible = false;
        }
        self.filter_rules.remove(index);
        self.filter_rules_original.remove(index);
    }

    fn filters(&mut self, ui: &mut egui::Ui) {
        if self.filter_rules_table != self.browse.table {
            self.filter_rules_table = self.browse.table.clone();
            self.filter_rules = self.browse.filters.clone();
            self.filter_rules_original = self.filter_rules.iter().cloned().map(Some).collect();
            if let Some(column) = &self.browse.filter_column {
                self.filter_rules.push(db::filters::Filter { enabled: true, column: column.clone(), operator: "Contains".into(), value: self.browse.filter.clone() });
                self.filter_rules_original.push(None);
            }
        }
        if self.filter_rules.is_empty() { self.filter_rules.push(db::filters::Filter::new(self.filter_column.clone())); self.filter_rules_original.push(None); }
        let mut apply = None;
        let mut remove = None;
        let mut insert = None;
        let mut clear = false;
        let mut apply_all = false;
        egui::Frame::new().fill(ui.visuals().faint_bg_color).inner_margin(egui::Margin::symmetric(6, 4)).show(ui, |ui| {
            // Keep every filter control on the same compact, rounded baseline.
            const CONTROL_HEIGHT: f32 = 22.0;
            for style in [egui::TextStyle::Body, egui::TextStyle::Button, egui::TextStyle::Small] {
                if let Some(font) = ui.style_mut().text_styles.get_mut(&style) { font.size *= 0.8; }
            }
            ui.spacing_mut().icon_width = 14.0;
            ui.spacing_mut().icon_width_inner = 8.0;
            ui.spacing_mut().icon_spacing = 3.0;
            ui.spacing_mut().interact_size.y = CONTROL_HEIGHT;
            ui.spacing_mut().button_padding = egui::vec2(8.0, 2.0);
            ui.spacing_mut().item_spacing = egui::vec2(5.0, 4.0);
            ui.visuals_mut().widgets.inactive.corner_radius = egui::CornerRadius::same(6);
            ui.visuals_mut().widgets.hovered.corner_radius = egui::CornerRadius::same(6);
            ui.visuals_mut().widgets.active.corner_radius = egui::CornerRadius::same(6);
            ui.visuals_mut().widgets.open.corner_radius = egui::CornerRadius::same(6);
            ui.add_enabled_ui(self.pending.is_none(), |ui| {
                for (index, rule) in self.filter_rules.iter_mut().enumerate() {
                    ui.push_id(index, |ui| ui.horizontal(|ui| {
                        ui.checkbox(&mut rule.enabled, "");
                        egui::ComboBox::from_id_salt("column").width(104.0).selected_text(&rule.column).show_ui(ui, |ui| {
                            for column in &self.columns { ui.selectable_value(&mut rule.column, column.name.clone(), &column.name); }
                            ui.separator();
                            ui.selectable_value(&mut rule.column, "Raw SQL".into(), "Raw SQL");
                        });
                        if rule.column != "Raw SQL" {
                            egui::ComboBox::from_id_salt("operator").width(80.0).selected_text(&rule.operator).show_ui(ui, |ui| {
                                for op in db::filters::OPERATORS { ui.selectable_value(&mut rule.operator, (*op).into(), *op); }
                            });
                        }
                        let no_value = rule.column != "Raw SQL" && rule.operator.starts_with("IS ");
                        let width = (ui.available_width() - (12.0 + 54.0 + 2.0 * CONTROL_HEIGHT + 3.0 * ui.spacing().item_spacing.x)).max(60.0);
                        let response = ui.add_enabled(!no_value, TextEdit::singleline(&mut rule.value).min_size(egui::vec2(0.0, CONTROL_HEIGHT)).vertical_align(egui::Align::Center).margin(egui::vec2(6.0, 2.0)).id(if index == 0 { egui::Id::new("table-filter-value") } else { egui::Id::new(("table-filter-value", index)) }).desired_width(width).hint_text(if rule.operator.ends_with("IN") { "[1, 2] or [\"a\", \"b\"]" } else if rule.column == "Raw SQL" { "SQL condition…" } else { "Value…" }));
                        if self.focus_filter { response.request_focus(); self.focus_filter = false; }
                        if ui.add_sized([54.0, CONTROL_HEIGHT], egui::Button::new("Apply")).on_hover_text("Apply this condition; other applied conditions stay unchanged").clicked() || (response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) { apply = Some(index); }
                        if ui.add_sized([CONTROL_HEIGHT, CONTROL_HEIGHT], egui::Button::new("−")).on_hover_text("Remove condition (removing the last condition turns filtering off)").clicked() { remove = Some(index); }
                        if ui.add_sized([CONTROL_HEIGHT, CONTROL_HEIGHT], egui::Button::new("+")).on_hover_text("Add condition").clicked() { insert = Some(index + 1); }
                    }));
                }
                ui.horizontal(|ui| {
                    let feedback_id = ui.id().with("filter-sql-copied-until");
                    let now = ui.input(|i| i.time);
                    let until = ui.ctx().data(|data| data.get_temp::<f64>(feedback_id)).unwrap_or(0.0);
                    let copied = now < until;
                    let icon = if copied { egui::include_image!("../assets/icons/lucide/check.svg") } else { egui::include_image!("../assets/icons/lucide/clipboard.svg") };
                    let button = egui::Button::image_and_text(egui::Image::new(icon).fit_to_exact_size(egui::vec2(12.0, 12.0)).tint(ui.visuals().text_color()), if copied { "Copied" } else { "Copy SQL" });
                    if copied { ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(until - now)); }
                    if ui.add_sized([84.0, CONTROL_HEIGHT], button).on_hover_text("Copy the draft WHERE clause").clicked() {
                        let dialect = self.session_dialect.unwrap_or_else(|| crate::sql::Dialect::for_engine(&self.engine));
                        match db::filters::predicate(&self.filter_rules, &self.columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>(), dialect) {
                            Ok(sql) => {
                                ui.ctx().copy_text(if sql.is_empty() { String::new() } else { format!("WHERE {sql}") });
                                ui.ctx().data_mut(|data| data.insert_temp(feedback_id, now + 1.5));
                            },
                            Err(error) => self.error = Some(error),
                        }
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    ui.scope(|ui| {
                    ui.spacing_mut().interact_size.x = 61.0;
                    ui.menu_button("Export", |ui| {
                        if ui.add_enabled(self.supports_table_export(), egui::Button::new("Applied filters as CSV…")).clicked() { self.export_table_dialog(ui.ctx(), db::ExportFormat::Csv); ui.close(); }
                        if ui.add_enabled(self.supports_table_export(), egui::Button::new("Applied filters as JSON…")).clicked() { self.export_table_dialog(ui.ctx(), db::ExportFormat::Json); ui.close(); }
                    });
                    });
                    ui.label(RichText::new("Match all enabled conditions").small().color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        apply_all = ui.add_sized([76.0, CONTROL_HEIGHT], egui::Button::new("Apply All")).clicked();
                        clear = ui.add_sized([54.0, CONTROL_HEIGHT], egui::Button::new("Clear")).clicked();
                    });
                });
            });
        });
        if let Some(index) = remove { self.remove_filter_rule(index); }
        if let Some(index) = insert { self.filter_rules.insert(index, db::filters::Filter::new(self.filter_column.clone())); self.filter_rules_original.insert(index, None); }
        if clear { self.apply_filter_rules(Vec::new()); if self.browse.filters.is_empty() { self.filter_rules.clear(); self.filter_rules_original.clear(); } }
        else if apply_all { self.apply_filter_rules(self.filter_rules.clone()); if self.browse.filters == self.filter_rules { self.filter_rules_original = self.filter_rules.iter().cloned().map(Some).collect(); } }
        else if let Some(index) = apply {
            let mut rules = self.browse.filters.clone();
            let original = self.filter_rules_original[index].as_ref();
            if let Some(position) = original.and_then(|original| rules.iter().position(|rule| rule == original)) {
                rules[position] = self.filter_rules[index].clone();
            } else { rules.push(self.filter_rules[index].clone()); }
            self.apply_filter_rules(rules.clone());
            if self.browse.filters == rules { self.filter_rules_original[index] = Some(self.filter_rules[index].clone()); }
        }
    }

    /// Pending requests retain the table's geometry without exposing stale cells.
    fn empty_data_grid(&self, ui: &mut egui::Ui, columns: &[String]) {
        let count = if columns.is_empty() { 5 } else { columns.len() };
        let scope = self.active_profile.as_ref().map(|identity| {
            if self.view == View::Query {
                crate::column_widths::Scope::Query {
                    profile: identity.id,
                    columns: columns.to_vec(),
                }
            } else {
                crate::column_widths::Scope::Table {
                    profile: identity.id,
                    table: self.browse.table.clone(),
                }
            }
        });
        let restored_id =
            ui.make_persistent_id(("restored-grid-widths", &scope, columns, self.tab));
        let defaults_id = ui.make_persistent_id(("content-column-widths", &scope, columns));
        let mut widths = ui
            .ctx()
            .data(|data| data.get_temp::<Vec<f32>>(restored_id))
            .or_else(|| {
                ui.ctx()
                    .data(|data| {
                        data.get_temp::<(std::sync::Weak<Grid>, Arc<Vec<f32>>)>(defaults_id)
                    })
                    .map(|(_, widths)| widths.as_ref().clone())
            })
            .unwrap_or_else(|| {
                if columns.is_empty() {
                    vec![crate::column_widths::DEFAULT_WIDTH; count]
                } else {
                    content_column_widths(
                        ui,
                        &Grid {
                            columns: columns.to_vec(),
                            ..Default::default()
                        },
                    )
                }
            });
        if let Some(scope) = &scope {
            let cache_id = ui.make_persistent_id(("prepared-column-widths", scope, columns));
            let keys = ui.ctx().data_mut(|data| {
                data.get_temp_mut_or_insert_with(cache_id, || {
                    Arc::new(crate::column_widths::Prepared::new(scope, columns))
                })
                .clone()
            });
            let saved = self.prefs.column_widths.prepared_widths(&keys);
            for (index, width) in widths.iter_mut().enumerate() {
                if self.prefs.column_widths.has_width(&keys, index) {
                    *width = saved[index];
                }
            }
        }
        let content_width = 38.0
            + widths.iter().sum::<f32>()
            + ui.spacing().item_spacing.x * (widths.len() + 1) as f32;
        let horizontal_overflow = content_width > ui.available_width() + 0.5;
        with_grid_scrollbars(ui, |ui| {
            egui::ScrollArea::horizontal()
                .scroll_bar_visibility(if horizontal_overflow {
                    egui::scroll_area::ScrollBarVisibility::AlwaysVisible
                } else {
                    egui::scroll_area::ScrollBarVisibility::AlwaysHidden
                })
                .id_salt((
                    "data-horizontal",
                    &self.browse.table,
                    self.view == View::Query,
                    self.tab,
                ))
                .show(ui, |ui| {
                    ui.set_min_width(content_width.max(ui.available_width()));
                    let mut table = TableBuilder::new(ui)
                        .id_salt(("loading-data", &scope, columns, self.tab))
                        .auto_shrink([false, false])
                        .striped(false)
                        .resizable(false)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .column(TableColumn::exact(38.0));
                    for width in &widths {
                        table = table.column(TableColumn::exact(*width).clip(true));
                    }
                    table
                        .sense(egui::Sense::hover())
                        .min_scrolled_height(0.0)
                        .header(25.0, |mut header| {
                            header.col(paint_grid_corner);
                            for index in 0..count {
                                header.col(|ui| {
                                    if let Some(name) = columns.get(index) {
                                        paint_column_header(ui, name, None);
                                    }
                                });
                            }
                        })
                        .body(|mut body| {
                            let widths = body.widths().to_vec();
                            paint_grid_backdrop(body.ui_mut(), &widths);
                        });
                });
        });
    }

    fn data_grid(&mut self, ui: &mut egui::Ui) {
        let stored = self.view == View::Query && self.tabs[self.tab].grid.is_stored();
        if stored
            && self.edit.is_none()
            && !self.dialog_owns_workspace_shortcuts()
            && !egui::Popup::is_any_open(ui.ctx())
            && self.tabs[self.tab]
                .result_grid_focus
                .is_some_and(|id| ui.memory(|m| m.has_focus(id)))
            && let Some(local) = self.row_selection.focused.or(self.selected)
        {
            let tab = &mut self.tabs[self.tab];
            let current = tab.result_pages.selected_offset() + local;
            let last = tab.grid.row_count().saturating_sub(1);
            let target = ui.input_mut(|input| {
                for (key, target) in [
                    (egui::Key::ArrowDown, current.saturating_add(1).min(last)),
                    (egui::Key::ArrowUp, current.saturating_sub(1)),
                    (egui::Key::Home, 0),
                    (egui::Key::End, last),
                    (egui::Key::PageDown, current.saturating_add(20).min(last)),
                    (egui::Key::PageUp, current.saturating_sub(20)),
                ] {
                    if input.consume_key(egui::Modifiers::NONE, key) {
                        return Some(target);
                    }
                }
                None
            });
            if let Some(target) = target
                && let Some((row, column)) = tab.result_pages.select(
                    &tab.grid,
                    target,
                    self.row_selection.cell_column,
                    ui.ctx(),
                )
            {
                self.selected = self.row_selection.click(row, false, false, None);
                self.row_selection.cell_column = column;
                self.row_selection.pending_focus = Some(row);
                self.row_selection.pending_cell_scroll = true;
                tab.result_pages
                    .pin_selection(self.selected, &self.row_selection.rows);
            }
        }
        let retained = (stored
            && self.tabs[self.tab]
                .result_pages
                .selection_outside_viewport())
        .then(|| {
            (
                self.selected.take(),
                std::mem::take(&mut self.row_selection),
            )
        });
        if stored {
            self.tabs[self.tab].result_pages.rendering = true;
        }
        self.data_grid_body(ui);
        if stored {
            if !self.tabs[self.tab].result_pages.all_selected
                && let Some(index) = self
                    .row_selection
                    .rows
                    .iter()
                    .copied()
                    .find(|index| self.tabs[self.tab].result_pages.is_preview(*index))
            {
                let tab = &mut self.tabs[self.tab];
                tab.result_pages.select(
                    &tab.grid,
                    tab.result_pages.offset + index,
                    self.row_selection.cell_column,
                    ui.ctx(),
                );
                self.selected = None;
                self.row_selection.clear();
            }
            self.tabs[self.tab].result_pages.rendering = false;
            if let Some((selected, selection)) = retained
                && self.tabs[self.tab].result_pages.selection_outside_viewport()
                && self.selected.is_none()
                && self.row_selection.rows.is_empty()
            {
                self.selected = selected;
                self.row_selection = selection;
                let focused = self.tabs[self.tab]
                    .result_grid_focus
                    .is_some_and(|id| ui.memory(|m| m.has_focus(id)));
                self.copy_rows_shortcut(ui.ctx(), focused);
            } else {
                self.tabs[self.tab]
                    .result_pages
                    .pin_selection(self.selected, &self.row_selection.rows);
            }
        }
    }

    fn data_grid_body(&mut self, ui: &mut egui::Ui) {
        let mut share_request = None;
        let grid = self.grid();
        if self.pending.is_some() && !grid.fetching {
            let names;
            let columns = if grid.columns.is_empty() && self.view == View::Data {
                names = self
                    .columns
                    .iter()
                    .map(|column| column.name.clone())
                    .collect::<Vec<_>>();
                &names
            } else {
                &grid.columns
            };
            self.empty_data_grid(ui, columns);
            return;
        }
        if grid.columns.is_empty() {
            ui.add_space(50.0);
            ui.vertical_centered(|ui| {
                if self.view == View::Query
                    && !self.tabs[self.tab].results.is_empty()
                    && self.pending.is_none()
                {
                    ui.heading("Statement completed");
                    ui.label(format!(
                        "{} rows affected · {:.1} ms",
                        grid.affected,
                        grid.elapsed.as_secs_f64() * 1000.0
                    ));
                    return;
                }
                ui.label(
                    RichText::new("Your results will appear here")
                        .size(20.0)
                        .color(MUTED),
                );
                ui.add_space(8.0);
                ui.label("Choose a table or run a SQL query.");
            });
            return;
        }
        // Keep keyboard ownership on the grid as selection moves between
        // virtualized rows. Moving focus to a new row resets egui's key filter.
        let grid_focus = ui.interact(
            ui.available_rect_before_wrap(),
            ui.make_persistent_id((
                "grid-keyboard",
                &self.browse.table,
                self.view == View::Query,
                self.tab,
            )),
            egui::Sense::click(),
        );
        if self.view == View::Query {
            self.tabs[self.tab].result_grid_focus = Some(grid_focus.id);
        }
        if self.view == View::Data && self.focus_page_grid && self.pending.is_none() {
            self.focus_page_grid = false;
            if ui.is_enabled() && ui.ctx().memory(|m| m.focused().is_none() || m.has_focus(grid_focus.id)) {
                grid_focus.request_focus();
            }
        }
        let stored = self.view == View::Query && grid.is_stored();
        let row_offset = if stored {
            self.tabs[self.tab].result_pages.offset
        } else {
            0
        };
        let logical_rows = if stored {
            self.tabs[self.tab].grid.row_count()
        } else {
            grid.rows.len()
        };
        let mut empty_body_double_click = false;
        let mut visible_rows = 0..0;
        let mut sort = None;
        let mut explicit_sort = None;
        let insert_ids = self.insert_ids();
        let mut edit = None;
        let mut cell_action = None;
        let mut row_action = None;
        let mut bulk_delete = None;
        let mut menu_action = None;
        let mut quick_filter = None;
        let mut follow_relation = None;
        let numeric_columns: Vec<bool> = grid
            .columns
            .iter()
            .map(|name| {
                self.view == View::Data
                    && self.columns.iter().any(|column| {
                        column.name == *name && numeric_column_type(&column.data_type)
                    })
            })
            .collect();
        let menu_can_insert = self.can_insert();
        #[cfg(not(target_arch = "wasm32"))]
        let menu_can_import = self.supports_csv_import() && self.pending.is_none();
        let selected_deleted = self.selected_rows_deleted();
        let navigation_target = self
            .row_selection
            .pending_focus
            .take()
            .filter(|i| *i < grid.rows.len() + insert_ids.len());
        let mut finish = false;
        let editable = self.can_edit_rows();
        // Staged edits are keyed by table. Query results only participate when
        // they exactly reproduce one base table's rows.
        let edit_table = self.staged_table().unwrap_or_default().to_owned();
        let edit_columns = self.edit_columns().to_vec();
        let missing_result_key = self.query_edit_target().is_some_and(|target| target.missing_key);
        let start_edit_key = (editable || missing_result_key || menu_can_insert)
            && grid_focus.has_focus()
            && self.edit.is_none()
            && self.review.is_none()
            && !self.connections
            && !self.history
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let width_scope = self.active_profile.as_ref().map(|identity| {
            if self.view == View::Query {
                crate::column_widths::Scope::Query {
                    profile: identity.id,
                    columns: grid.columns.clone(),
                }
            } else {
                crate::column_widths::Scope::Table {
                    profile: identity.id,
                    table: self.browse.table.clone(),
                }
            }
        });
        let prepared_widths = width_scope.as_ref().map(|scope| {
            let cache_id = ui.make_persistent_id(("prepared-column-widths", scope, &grid.columns));
            ui.ctx().data_mut(|data| {
                data.get_temp_mut_or_insert_with(cache_id, || {
                    Arc::new(crate::column_widths::Prepared::new(scope, &grid.columns))
                })
                .clone()
            })
        });
        let defaults_id =
            ui.make_persistent_id(("content-column-widths", &width_scope, &grid.columns));
        let defaults = ui
            .ctx()
            .data(|data| data.get_temp::<(std::sync::Weak<Grid>, Arc<Vec<f32>>)>(defaults_id))
            .filter(|(source, _)| std::ptr::eq(source.as_ptr(), Arc::as_ptr(&grid)) || (grid.stream_id != 0 && ui.ctx().data(|data| data.get_temp::<u64>(defaults_id.with("stream"))) == Some(grid.stream_id)))
            .map(|(_, widths)| widths)
            .unwrap_or_else(|| {
                let widths = Arc::new(content_column_widths(ui, &grid));
                ui.ctx().data_mut(|data| {
                    data.insert_temp(defaults_id.with("stream"), grid.stream_id);
                    data.insert_temp(defaults_id, (Arc::downgrade(&grid), widths.clone()))
                });
                widths
            });
        let mut initial_widths = defaults.as_ref().clone();
        if let Some(keys) = &prepared_widths {
            let saved = self.prefs.column_widths.prepared_widths(keys);
            for (index, width) in initial_widths.iter_mut().enumerate() {
                if self.prefs.column_widths.has_width(keys, index) {
                    *width = saved[index];
                }
            }
        }
        let sizing_id = ui.make_persistent_id((
            "grid-column-sizing",
            &self.browse.table,
            self.view == View::Query,
            if self.view == View::Query { self.tabs[self.tab].id } else { self.active_table_tab.unwrap_or(0) },
            &grid.columns,
        ));
        let restored_widths_id = ui.make_persistent_id((
            "restored-grid-widths",
            &width_scope,
            &grid.columns,
            if self.view == View::Query { self.tabs[self.tab].id } else { self.active_table_tab.unwrap_or(0) },
        ));
        let previous_widths = ui
            .ctx()
            .data(|data| data.get_temp::<Vec<f32>>(restored_widths_id));
        let mut restore_widths = previous_widths.as_ref() != Some(&initial_widths);
        if prepared_widths.is_none()
            && let Some(previous) = &previous_widths
        {
            initial_widths.clone_from(previous);
            restore_widths = false;
        }
        let fit_columns = ui
            .ctx()
            .data_mut(|data| data.remove_temp::<bool>(sizing_id).unwrap_or(false));
        let widths_id = sizing_id.with("widths");
        let measured_width = ui.ctx().data(|data| data.get_temp::<f32>(widths_id));
        let gutter_width = if grid.is_stored() {
            38.0 + (grid.row_count().max(1).ilog10() + 1).saturating_sub(4) as f32 * 7.0
        } else {
            38.0
        };
        let expected_width = gutter_width
            + initial_widths.iter().sum::<f32>()
            + ui.spacing().item_spacing.x * (initial_widths.len() + 1) as f32;
        let content_width = if restore_widths {
            expected_width
        } else {
            measured_width.unwrap_or(expected_width)
        };
        let horizontal_overflow = content_width > ui.available_width() + 0.5;
        with_grid_scrollbars(ui, |ui| {
            egui::ScrollArea::horizontal()
            .wheel_before_layout(true)
            .scroll_bar_visibility(if horizontal_overflow { egui::scroll_area::ScrollBarVisibility::AlwaysVisible } else { egui::scroll_area::ScrollBarVisibility::AlwaysHidden })
            .id_salt((
                "data-horizontal",
                &self.browse.table,
                self.view == View::Query,
                if self.view == View::Query { self.tabs[self.tab].id } else { self.active_table_tab.unwrap_or(0) },
            ))
            .show(ui, |ui| {
                let width = content_width.max(ui.available_width());
                ui.set_min_width(width);
                let table_salt = (
                    "data", &width_scope, &grid.columns, &self.browse.table,
                    self.view == View::Query, if self.view == View::Query { self.tabs[self.tab].id } else { self.active_table_tab.unwrap_or(0) },
                );
                let table_state_id = ui.id().with(egui::Id::new(table_salt));
                let resize_intent_id = table_state_id.with("user-resized-columns");
                let resized_columns = ui.ctx().data_mut(|data| data.remove_temp::<Vec<usize>>(resize_intent_id).unwrap_or_default());
                let mut selection_overlays = Vec::new();
                let mut horizontal_scroll_target = None;
                let mut builder = TableBuilder::new(ui)
                    .wheel_before_layout(true)
                    .id_salt(table_salt)
                    .striped(false)
                    .auto_shrink([false, false])
                    .resizable(true)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(TableColumn::exact(gutter_width))
                    .sense(egui::Sense::click())
                    .min_scrolled_height(0.0);
                for initial_width in &initial_widths {
                    builder = builder.column(
                        TableColumn::initial(*initial_width)
                            .at_least(crate::column_widths::MIN_WIDTH)
                            .at_most(crate::column_widths::MAX_WIDTH)
                            .clip(true)
                            .auto_size_this_frame(fit_columns),
                    );
                }
                if restore_widths { builder.reset(); }
                if let Some(index) = navigation_target {
                    builder = builder.scroll_to_row(index + row_offset, None);
                }
                if let Some(edit) = self.edit.as_ref().filter(|e| e.focus && !e.inspector)
                    && let Some(index) = grid.rows.iter().position(|row| *row == edit.row) {
                    builder = builder.scroll_to_row(index, None);
                }
                if let Some(id) = self.edit.as_ref().filter(|e| e.focus).and_then(|e| e.insert_id)
                    && let Some(i) = insert_ids.iter().position(|item| *item == id) {
                    builder = builder.scroll_to_row(grid.rows.len() + i, None);
                }
                builder.header(25.0, |mut header| {
                        header.col(|ui| {
                            paint_grid_corner(ui);
                            if ui.interact(ui.max_rect(), ui.id().with("fit-columns"), egui::Sense::click())
                                .on_hover_text("Fit columns to visible content")
                                .clicked()
                            {
                                ui.ctx().data_mut(|data| data.insert_temp(sizing_id, true));
                                ui.ctx().request_repaint();
                            }
                        });
                        for name in &grid.columns {
                            if !fit_columns && header.skip_invisible_column() { continue; }
                            header.col(|ui| {
                                if !fit_columns && !ui.is_sizing_pass() && !ui.is_rect_visible(ui.max_rect()) {
                                    return;
                                }
                                if self.view == View::Query {
                                    paint_column_header(ui, name, None);
                                    return;
                                }
                                let direction = self
                                    .browse
                                    .sort
                                    .as_ref()
                                    .filter(|(c, _)| c == name)
                                    .map(|(_, d)| *d);
                                let response = paint_column_header(ui, name, direction);
                                response.context_menu(|ui| {
                                    ui.add_enabled_ui(self.pending.is_none(), |ui| {
                                        for (label, descending) in [("Sort ascending", false), ("Sort descending", true)] {
                                            if ui.selectable_label(direction == Some(descending), label).clicked() {
                                                explicit_sort = Some(Some((name.clone(), descending)));
                                                ui.close();
                                            }
                                        }
                                        ui.separator();
                                        if ui.add_enabled(self.browse.sort.is_some(), egui::Button::new("Restore default order"))
                                            .on_hover_text("Clear the selected column sort and use the table's default order")
                                            .clicked() {
                                            explicit_sort = Some(None);
                                            ui.close();
                                        }
                                    });
                                });
                                if response.on_hover_text(match direction {
                                    None => "Sort descending",
                                    Some(true) => "Sort ascending",
                                    Some(false) => "Clear column sort",
                                }).clicked() && self.pending.is_none() {
                                    sort = Some(name.clone());
                                }
                            });
                        }
                    })
                    .body(|mut body| {
                        let table_clip = body.ui_mut().clip_rect();
                        let widths = body.widths().to_vec();
                        if !body.ui_mut().is_sizing_pass() {
                            if !restore_widths && let (Some(keys), Some(previous)) = (&prepared_widths, &previous_widths) {
                                self.shared_preferences_dirty |= self.prefs.column_widths.record_changed(keys, &widths[1..], previous, &resized_columns);
                            }
                            body.ui_mut().ctx().data_mut(|data| data.insert_temp(restored_widths_id, widths[1..].to_vec()));
                        }
                        let total_width = widths.iter().sum::<f32>() + body.ui_mut().spacing().item_spacing.x * widths.len() as f32;
                        body.ui_mut().ctx().data_mut(|data| data.insert_temp(widths_id, total_width));
                        // Resolve the press before painting any row. Selecting at the
                        // end of a row draws both the old highlight and old text colors
                        // for another frame, even though selection state is already set.
                        let ui = body.ui_mut();
                        let origin = ui.available_rect_before_wrap().min;
                        let pitch = 22.0 + ui.spacing().item_spacing.y;
                        // Row tails are selectable row space; only space below all
                        // loaded/pending rows is empty body space.
                        let content_right = origin.x + total_width;
                        let content_bottom = origin.y + pitch * (logical_rows + insert_ids.len()) as f32;
                        let below = egui::Rect::from_min_max(egui::pos2(table_clip.left(), content_bottom), table_clip.max).intersect(table_clip);
                        if below.is_positive() {
                            let blank = ui.interact(below, grid_focus.id.with("blank-below-rows"), egui::Sense::click());
                            if !self.dialog_owns_workspace_shortcuts() && !egui::Popup::is_any_open(ui.ctx()) {
                                if blank.clicked() && self.finish_cell_edit() {
                                    self.selected = None;
                                    self.row_selection.clear();
                                    if stored { self.tabs[self.tab].result_pages.clear_selection(); }
                                    grid_focus.request_focus();
                                    ui.ctx().request_repaint();
                                }
                                empty_body_double_click |= menu_can_insert
                                    && same_target_double_click(&blank, grid_focus.id.with("empty-body"));
                            }
                        }
                        let tail = egui::Rect::from_min_max(egui::pos2(content_right, origin.y.max(table_clip.top())),
                            egui::pos2(table_clip.right(), content_bottom.min(table_clip.bottom()))).intersect(table_clip);
                        if tail.is_positive() {
                            let response = ui.interact(tail, grid_focus.id.with("row-tails"), egui::Sense::click());
                            if response.clicked() && !self.dialog_owns_workspace_shortcuts()
                                && !egui::Popup::is_any_open(ui.ctx()) && self.finish_cell_edit()
                            {
                                grid_focus.request_focus();
                                ui.ctx().request_repaint();
                            }
                        }
                        let press = ui.input(|input| input.events.iter().rev().find_map(|event| {
                            match event {
                                egui::Event::PointerButton { pos, button, pressed: true, modifiers } if matches!(button, egui::PointerButton::Primary | egui::PointerButton::Secondary) => Some((*pos, *modifiers, *button == egui::PointerButton::Secondary)),
                                _ => None,
                            }
                        }));
                        if let Some((pos, modifiers, secondary)) = press
                            && ui.is_enabled() && !ui.is_sizing_pass()
                            && ui.rect_contains_pointer(table_clip)
                            && pos.x >= origin.x && pos.x < table_clip.right()
                            && pos.y >= origin.y
                        {
                            let index = (((pos.y - origin.y) / pitch).floor() as usize).checked_sub(row_offset).unwrap_or(usize::MAX);
                            if index < grid.rows.len() + insert_ids.len()
                                && (!self.edit.as_ref().is_some_and(|e| !e.bulk_rows.is_empty()) || self.finish_cell_edit())
                            {
                                let mut clicked_column = None;
                                let mut right = origin.x;
                                for (column, width) in widths.iter().enumerate() {
                                    right += width + ui.spacing().item_spacing.x;
                                    if pos.x < right {
                                        if column > 0 { self.row_selection.cell_column = column - 1; clicked_column = Some(column - 1); }
                                        break;
                                    }
                                }
                                if index >= grid.rows.len() {
                                    // Pending rows have stable draft IDs, not loaded-row identities.
                                    // Keep them out of loaded-row bulk actions while sharing cell geometry.
                                    self.row_selection.focus_pending(index);
                                    self.selected = Some(index);
                                    if let Some(column) = clicked_column { self.row_selection.cell_column = column; }
                                    self.row_selection.cell_columns = clicked_column.map(|column| (column, column));
                                } else {
                                    self.selected = if secondary { self.row_selection.context_click(index) } else { self.row_selection.click(index, modifiers.shift, modifiers.command,
                                        self.selected.filter(|i| *i < grid.rows.len())) };
                                }
                                if index < grid.rows.len() && !secondary && !modifiers.shift && !modifiers.command {
                                    self.row_selection.cell_columns = clicked_column.map(|c| (c, c));
                                    self.row_selection.drag_anchor = Some((index, clicked_column));
                                }
                                if self.edit.is_none() { grid_focus.request_focus(); }
                            } else if stored && pos.x >= content_right {
                                let global = ((pos.y - origin.y) / pitch).floor() as usize;
                                if global < logical_rows && self.finish_cell_edit() {
                                    self.selected = None;
                                    self.row_selection.clear();
                                    let tab = &mut self.tabs[self.tab];
                                    tab.result_pages.clear_selection();
                                    if let Some((row, _)) = tab.result_pages.select(&tab.grid, global, 0, ui.ctx()) {
                                        self.selected = self.row_selection.click(row, false, false, None);
                                    }
                                    grid_focus.request_focus();
                                }
                            }
                        }
                        if self.row_selection.drag_anchor.is_some() && self.edit.is_none()
                            && ui.is_enabled() && !ui.is_sizing_pass()
                            && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
                            && table_clip.contains(pos) && pos.y >= origin.y
                            && ui.input(|i| i.pointer.primary_down() && i.pointer.is_decidedly_dragging())
                        {
                            let index = (((pos.y - origin.y) / pitch).floor() as usize).checked_sub(row_offset).unwrap_or(usize::MAX);
                            let mut right = origin.x;
                            let mut column = 0;
                            for (i, width) in widths.iter().enumerate() {
                                right += width + ui.spacing().item_spacing.x;
                                column = i.saturating_sub(1);
                                if pos.x < right { break; }
                            }
                            if index < grid.rows.len() {
                                self.selected = self.row_selection.drag_to(index, column);
                                grid_focus.request_focus();
                                ui.ctx().request_repaint();
                            }
                        }
                        if !ui.input(|i| i.pointer.primary_down()) {
                            self.row_selection.drag_anchor = None;
                        }
                        paint_grid_backdrop(body.ui_mut(), &widths);
                        paint_grid_selected_rows(body.ui_mut(), &widths,
                            self.row_selection.rows.iter().copied().chain(self.selected.filter(|index| !self.row_selection.rows.contains(index)))
                                .filter(|index| *index < grid.rows.len()).map(|index| index + row_offset)
                                .chain(self.tabs[self.tab].result_pages.retained_selection().filter(|_| stored))
                                .chain((((table_clip.top() - origin.y).max(0.0) / pitch) as usize..(((table_clip.bottom() - origin.y).max(0.0) / pitch).ceil() as usize).min(logical_rows))
                                    .filter(|_| stored && self.tabs[self.tab].result_pages.all_selected)));
                        selection_overlays = grid_selection_rects(body.ui_mut(), &widths,
                            self.row_selection.cell_columns,
                            self.row_selection.rows.iter().copied().filter(|index| *index < grid.rows.len()).map(|index| index + row_offset)
                                .chain(self.selected.filter(|index| *index >= grid.rows.len() && *index < grid.rows.len() + insert_ids.len())))
                            .into_iter().map(|rect| (rect, table_clip)).collect();
                        body.rows(22.0, logical_rows + insert_ids.len(), |mut row| {
                            let global = row.index();
                            visible_rows.start = if visible_rows.is_empty() { global } else { visible_rows.start.min(global) };
                            visible_rows.end = visible_rows.end.max(global + 1);
                            if stored && (global < row_offset || global >= row_offset + grid.rows.len()) {
                                row.col(|ui| {
                                    paint_row_number(ui, &(global + 1).to_string());
                                    // Static, row-wide skeleton: no changing layout or idle animation.
                                    let cell = ui.max_rect();
                                    let rect = egui::Rect::from_min_max(
                                        egui::pos2(cell.right().max(table_clip.left()) + 10.0, cell.center().y - 3.0),
                                        egui::pos2(table_clip.right() - 10.0, cell.center().y + 3.0),
                                    );
                                    if rect.is_positive() {
                                        let mut painter = ui.painter().clone();
                                        painter.set_clip_rect(table_clip);
                                        painter.rect_filled(
                                            rect, 3.0,
                                            ui.visuals().weak_text_color().gamma_multiply(0.18),
                                        );
                                    }
                                });
                                for _ in 0..grid.columns.len() {
                                    if row.skip_invisible_column() { continue; }
                                    row.col(|_| {});
                                }
                                return;
                            }
                            let index = global - row_offset;
                            if index >= grid.rows.len() {
                                if let Some(rect) = self.insert_grid_row(&mut row, insert_ids[index - grid.rows.len()], index, table_clip, &grid_focus, start_edit_key) {
                                    horizontal_scroll_target = Some(rect);
                                }
                                return;
                            }
                            let deleting = !edit_table.is_empty() && row_is_deleted(&self.changes, &edit_table, &grid.rows[index]);
                            let row_selected = self.selected == Some(index) || self.row_selection.rows.contains(&index)
                                || (stored && (self.tabs[self.tab].result_pages.all_selected || self.tabs[self.tab].result_pages.selected_global(global)));
                            row.set_hovered(false);
                            row.set_selected(false);
                            row.col(|ui| {
                                paint_row_number(ui, &(index
                                            + 1
                                            + if self.view == View::Data {
                                                self.browse.offset
                                            } else if self.view == View::Query {
                                                self.tabs[self.tab].result_pages.offset
                                            } else {
                                                0
                                            })
                                        .to_string());
                            });
                            // Selection was painted across the entire viewport, including blank columns.
                            row.set_selected(false);
                            let mut released = false;
                            for (column, original_value) in grid.rows[index].iter().enumerate() {
                                let staged = if !edit_table.is_empty() { self.changes.iter().find_map(|change| match change {
                                    Change::Cell { table, column: name, original, value, original_columns } if original_columns.as_ref().is_none_or(|names| names == &grid.columns) && table == edit_table.as_str() && name == &grid.columns[column] && original == &grid.rows[index] => Some(value),
                                    _ => None,
                                }) } else { None };
                                let value = staged.unwrap_or(original_value);
                                let active_cell = self.row_selection.focused == Some(index)
                                    && self.row_selection.rows.contains(&index)
                                    && self.row_selection.cell_column.min(grid.columns.len().saturating_sub(1)) == column;
                                let editing = self.edit.as_ref().is_some_and(|e| !e.inspector && e.table == edit_table.as_str() && e.column == grid.columns[column] && e.row == grid.rows[index]);
                                if !fit_columns && !editing
                                    && !(active_cell && (self.row_selection.pending_cell_scroll || start_edit_key))
                                    && row.skip_invisible_column()
                                {
                                    continue;
                                }
                                let (_, response) = row.col(|ui| {
                                    // Rows are virtualized by TableBuilder; cull offscreen columns
                                    // before formatting values or constructing text widgets. Keep
                                    // sizing and focused editors/navigation alive outside the clip.
                                    if !fit_columns && !ui.is_sizing_pass()
                                        && !editing
                                        && !(active_cell && self.row_selection.pending_cell_scroll)
                                        && !ui.is_rect_visible(ui.max_rect())
                                    {
                                        return;
                                    }
                                    if editing {
                                        // Restore the whole cell, including its gutters, so text
                                        // selection stands out from the selected row around it.
                                        paint_cell_background(ui, table_clip, grid_row_fill(ui, global));
                                    } else if deleting {
                                        let fill = if ui.visuals().dark_mode { Color32::from_rgb(100, 35, 40) } else { Color32::from_rgb(255, 210, 213) };
                                        paint_cell_background(ui, table_clip, fill);
                                    } else if staged.is_some() {
                                        paint_cell_background(ui, table_clip, pending_fill(ui));
                                    }
                                    if active_cell && self.row_selection.pending_cell_scroll {
                                        horizontal_scroll_target = Some(ui.max_rect());
                                        ui.scroll_to_rect(ui.max_rect(), None);
                                        self.row_selection.pending_cell_scroll = false;
                                    }
                                    if editing && edit_columns.get(column).is_some_and(|c| crate::date_picker::kind(&c.data_type).is_some()) {
                                        // DataGrip-style: a calendar button inside the cell editor.
                                        let rect = ui.max_rect();
                                        let button = egui::Rect::from_min_max(egui::pos2(rect.right() - 22.0, rect.top()), rect.max);
                                        if crate::icons::button(&mut ui.new_child(egui::UiBuilder::new().max_rect(button)), "calendar", egui::vec2(20.0, rect.height().min(20.0)), false)
                                            .on_hover_text("Choose from calendar").clicked()
                                        {
                                            menu_action = Some(("date", column, index));
                                        }
                                        ui.scope_builder(egui::UiBuilder::new().max_rect(egui::Rect::from_min_max(rect.min, egui::pos2(button.left(), rect.bottom()))), |ui| {
                                            finish |= inline_value(ui, &mut self.edit);
                                        });
                                        if self.edit.is_none() {
                                            grid_focus.request_focus();
                                            ui.ctx().request_repaint();
                                        }
                                        return;
                                    }
                                    if editing {
                                        finish |= inline_value(ui, &mut self.edit);
                                        if self.edit.is_none() {
                                            grid_focus.request_focus();
                                            ui.ctx().request_repaint();
                                        }
                                        return;
                                    }
                                    let numeric = matches!(value, Value::Integer(_) | Value::Real(_)) || numeric_columns[column];
                                    let text = db::preview(value, 180);
                                    let color = if deleting || staged.is_some() { ui.visuals().text_color() } else if row_selected { ui.visuals().selection.stroke.color } else { match value {
                                        Value::Null | Value::Blob(_) => MUTED,
                                        Value::Integer(_) | Value::Real(_) => ui.visuals().text_color(),
                                        _ if text == "Active" || text == "Paid" => GREEN,
                                        _ => ui.visuals().text_color(),
                                    }};
                                    let relationship = (self.view == View::Data).then(|| self.foreign_keys.iter().find(|key| key.columns.contains(&grid.columns[column]))).flatten();
                                    if let Some(key) = relationship {
                                        let rect = ui.max_rect();
                                        let arrow = egui::Rect::from_center_size(egui::pos2(rect.right() - 8.0, rect.center().y), egui::vec2(16.0, rect.height()));
                                        let available = key.can_follow(&grid.columns, &grid.rows[index]) && !deleting && staged.is_none() && self.pending.is_none();
                                        let response = ui.interact(arrow, ui.id().with("follow-foreign-key"), if available { egui::Sense::click() } else { egui::Sense::hover() });
                                        // Reserve the arrow's space so long values never paint underneath it.
                                        let text_rect = egui::Rect::from_min_max(rect.min, egui::pos2(arrow.left() - 3.0, rect.bottom()));
                                        ui.scope_builder(egui::UiBuilder::new().max_rect(text_rect), |ui| { ui.set_clip_rect(ui.clip_rect().intersect(text_rect)); paint_grid_text_aligned(ui, text.as_ref(), color, fit_columns, numeric); });
                                        let arrow_color = if available && row_selected { ui.visuals().selection.stroke.color } else if available && response.hovered() { ui.visuals().hyperlink_color } else { ui.visuals().weak_text_color() };
                                        crate::icons::paint(ui.painter(), arrow.center(), "arrow-right", 12.0, arrow_color);
                                        if response.clicked() { follow_relation = Some((key.clone(), grid.rows[index].clone())); }
                                        response.on_hover_text(if available { format!("Open {} · {}", key.table, key.referenced_columns.join(", ")) } else { "No saved related value to follow".into() });
                                    } else {
                                        paint_grid_text_aligned(ui, text.as_ref(), color, fit_columns, numeric);
                                    }
                                });
                                let response = if edit_columns.as_slice().get(column).is_some_and(|c| c.generated) {
                                    response.on_hover_text("Generated by the database · read-only")
                                } else { response };
                                if !editing {
                                    response.context_menu(|ui| {
                                        ui.set_width(280.0);
                                        if stored && self.tabs[self.tab].result_pages.all_selected {
                                            if ui.button("Copy all rows").clicked() {
                                                let tab = &mut self.tabs[self.tab]; tab.result_pages.copy_all(&tab.grid, ui.ctx()); ui.close();
                                            }
                                            ui.separator();
                                            if let Some(quick) = result_share::menu(ui) { share_request = Some((quick, index)); }
                                            return;
                                        }
                                        if stored && self.tabs[self.tab].result_pages.is_preview(index) {
                                            if let Some(quick) = result_share::menu(ui) { share_request = Some((quick, index)); }
                                            ui.separator();
                                            ui.label("Loading full row…");
                                            let tab = &mut self.tabs[self.tab];
                                            tab.result_pages.select(&tab.grid, row_offset + index, column, ui.ctx());
                                            return;
                                        }
                                        let writable = editable && !deleting && !edit_columns.as_slice().get(column).is_some_and(|c| c.generated) && !matches!(value, Value::Blob(_));
                                        if ui.button("Quick Look Editor").clicked() { menu_action = Some(("inspect", column, index)); ui.close(); }
                                        let json_typed = edit_columns.get(column).is_some_and(|c| crate::json_editor::is_json_type(&c.data_type));
                                        if json_typed || matches!(value, Value::Text(text) if crate::json_editor::looks_like_json(text)) {
                                            let label = if writable && matches!(value, Value::Text(_) | Value::Null) { "Edit JSON…" } else { "View JSON…" };
                                            if ui.button(label).clicked() { menu_action = Some(("json", column, index)); ui.close(); }
                                        }
                                        if let Some(kind) = edit_columns.get(column).and_then(|c| crate::date_picker::kind(&c.data_type))
                                            && ui.add_enabled(writable && matches!(value, Value::Text(_) | Value::Null), egui::Button::new(match kind {
                                                crate::date_picker::Kind::Date => "Choose Date…",
                                                crate::date_picker::Kind::Time => "Choose Time…",
                                                _ => "Choose Date & Time…",
                                            })).clicked()
                                        {
                                            menu_action = Some(("date", column, index));
                                            ui.close();
                                        }
                                        ui.add_enabled_ui(writable, |ui| ui.menu_button("Set Value", |ui| {
                                            if ui.button("Edit value…").clicked() { menu_action = Some(("edit", column, index)); ui.close(); }
                                            if ui.add_enabled(!edit_columns.as_slice().get(column).is_some_and(|c| c.not_null), egui::Button::new("NULL")).clicked() { menu_action = Some(("null", column, index)); ui.close(); }
                                            if let Some(kind) = edit_columns.get(column).and_then(|c| crate::date_picker::kind(&c.data_type))
                                                && ui.button(if kind == crate::date_picker::Kind::Date { "Today" } else { "Now" }).clicked()
                                            {
                                                menu_action = Some(("now", column, index));
                                                ui.close();
                                            }
                                            if ui.button("Empty string").clicked() { menu_action = Some(("empty", column, index)); ui.close(); }
                                        }));
                                        ui.separator();
                                        if ui.add_enabled(self.pending.is_none() && self.view == View::Data, egui::Button::new("Refresh")).clicked() { menu_action = Some(("refresh", column, index)); ui.close(); }
                                        ui.separator();
                                        if ui.add_enabled(writable, egui::Button::new("Paste value…")).on_hover_text("Paste into the focused cell editor; confirm before staging").clicked() { menu_action = Some(("paste", column, index)); ui.close(); }
                                        if ui.add_enabled(writable, egui::Button::new("Paste to Selected Cells…")).on_hover_text("Paste one value into the selected rows in this column; confirm before staging").clicked() { menu_action = Some(("paste_selected", column, index)); ui.close(); }
                                        if ui.add_enabled(menu_can_insert, egui::Button::new("Add Row")).clicked() { menu_action = Some(("add", column, index)); ui.close(); }
                                        if ui.add_enabled(menu_can_insert && !selected_deleted, egui::Button::new("Duplicate Selected Rows")).clicked() { menu_action = Some(("duplicate", column, index)); ui.close(); }
                                        ui.separator();
                                        if ui.button("Copy cell").clicked() { ui.ctx().copy_text(db::clipboard_text(value)); ui.close(); }
                                        if let Some(quick) = result_share::menu(ui) { share_request = Some((quick, index)); }
                                        for (label, selected_column) in [("Copy Rows", None), ("Copy Selected Cells", Some(column))] {
                                            if ui.button(label).clicked() {
                                                let result = row_copy::formatted(&grid.columns, self.row_selection.copy_indices(index).into_iter().filter_map(|i| grid.rows.get(i).map(Vec::as_slice)), &self.changes, (!edit_table.is_empty()).then_some(edit_table.as_str()), selected_column, row_copy::Format::Plain, self.session_dialect.unwrap_or_else(|| crate::sql::Dialect::for_engine(&self.engine)));
                                                match result { Ok(text) => ui.ctx().copy_text(text), Err(error) => self.error = Some(error) }
                                                ui.close();
                                            }
                                            ui.menu_button(format!("{label} As"), |ui| {
                                                for (label, format) in row_copy::FORMATS {
                                                    if ui.add_enabled(!matches!(format, row_copy::Format::Insert) || self.view == View::Data, egui::Button::new(*label)).clicked() {
                                                        let result = row_copy::formatted(&grid.columns, self.row_selection.copy_indices(index).into_iter().filter_map(|i| grid.rows.get(i).map(Vec::as_slice)), &self.changes, (!edit_table.is_empty()).then_some(edit_table.as_str()), selected_column, *format, self.session_dialect.unwrap_or_else(|| crate::sql::Dialect::for_engine(&self.engine)));
                                                        match result { Ok(text) => ui.ctx().copy_text(text), Err(error) => self.error = Some(error) }
                                                        ui.close();
                                                    }
                                                }
                                            });
                                        }
                                        if ui.button("Copy All Column Values (Current Page)").clicked() {
                                            match row_copy::formatted(&grid.columns, grid.rows.iter().map(Vec::as_slice), &self.changes, (!edit_table.is_empty()).then_some(edit_table.as_str()), Some(column), row_copy::Format::Plain, crate::sql::Dialect::for_engine(&self.engine)) { Ok(text) => ui.ctx().copy_text(text), Err(error) => self.error = Some(error) }
                                            ui.close();
                                        }
                                        ui.separator();
                                        ui.add_enabled_ui(self.view == View::Data && self.pending.is_none(), |ui| ui.menu_button("Quick Filter", |ui| {
                                            for op in db::filters::OPERATORS {
                                                let needs_value = !op.starts_with("IS ");
                                                if ui.add_enabled(!needs_value || !matches!(value, Value::Null | Value::Blob(_)), egui::Button::new(format!("{} {} {}", grid.columns[column], op, if needs_value { db::preview(value, 36).into_owned() } else { String::new() }))).clicked() {
                                                    let text = if op.ends_with("IN") { serde_json::to_string(&vec![db::clipboard_text(value)]).unwrap() } else { db::clipboard_text(value) };
                                                    quick_filter = Some(db::filters::Filter { enabled: true, column: grid.columns[column].clone(), operator: (*op).into(), value: text });
                                                    ui.close();
                                                }
                                            }
                                        }));
                                        #[cfg(not(target_arch = "wasm32"))]
                                        {
                                            ui.separator();
                                            if ui.add_enabled(menu_can_import, egui::Button::new("Import CSV…")).clicked() { menu_action = Some(("import", column, index)); ui.close(); }
                                            ui.menu_button("Export Current Page", |ui| {
                                                if ui.button("CSV…").clicked() { menu_action = Some(("export_csv", column, index)); ui.close(); }
                                                if ui.button("JSON…").clicked() { menu_action = Some(("export_json", column, index)); ui.close(); }
                                            });
                                        }
                                        ui.separator();
                                        if self.row_selection.rows.len() > 1 && self.row_selection.rows.contains(&index) {
                                            let restore = selected_deleted;
                                            let label = format!("{} {} selected rows", if restore { "Restore" } else { "Delete" }, self.row_selection.rows.len());
                                            if ui.add_enabled(editable, egui::Button::new(label)).clicked() {
                                                bulk_delete = Some(!restore);
                                                ui.close();
                                            }
                                        } else if ui.add_enabled(editable, egui::Button::new(if deleting { "Restore row" } else { "Delete row" })).clicked() {
                                            row_action = Some((index, grid.rows[index].clone(), deleting));
                                            ui.close();
                                        }
                                        let writable = editable && !deleting && !edit_columns.as_slice().get(column).is_some_and(|c| c.generated);
                                        if ui.add_enabled(writable && staged.is_some(), egui::Button::new("Revert cell")).clicked() {
                                            cell_action = Some(CellEdit { bulk_rows: Vec::new(), bulk_changed: false, undo_initialized: false, insert_id: None, advance: 0, table: edit_table.clone(), row: grid.rows[index].clone(), original_value: original_value.clone(), column: grid.columns[column].clone(), text: if matches!(original_value, Value::Null) { String::new() } else { db::display(original_value) }, kind: match original_value { Value::Null => 0, Value::Integer(_) => 1, Value::Real(_) => 2, Value::Blob(_) => 4, _ => 3 }, focus: false, inspector: false });
                                            ui.close();
                                        }
                                    });
                                }
                                let cell_press = primary_pressed(&response);
                                if cell_press { self.row_selection.cell_column = column; }
                                released |= response.clicked();
                                let double_clicked = same_target_double_click(&response, egui::Id::new(("grid-cell", &self.browse.table, self.view == View::Query, self.tabs[self.tab].id, Arc::as_ptr(&grid) as usize, index, column)));
                                let activated = double_clicked || (start_edit_key && active_cell);
                                if activated && missing_result_key {
                                    self.error = Some("Cannot edit this result. Include every primary-key column in your SELECT query, then run it again.".into());
                                }
                                // JSON documents get the multi-line editor, or a viewer when read-only.
                                let json_cell = activated && !deleting && !(stored && self.tabs[self.tab].result_pages.is_preview(index))
                                    && (edit_columns.get(column).is_some_and(|c| crate::json_editor::is_json_type(&c.data_type))
                                        || (!editable && matches!(value, Value::Text(text) if crate::json_editor::looks_like_json(text))));
                                if json_cell {
                                    menu_action = Some(("json", column, index));
                                } else if double_clicked && !editable && !missing_result_key && self.view == View::Query {
                                    self.status = if grid.is_stored() { "Large result snapshots are read-only. Open the table browser or run a narrower query to edit rows.".into() } else { read_only_result_hint(self.safe, edit_table.is_empty()) };
                                }
                                if activated && !json_cell
                                    && editable
                                    && !deleting
                                    && !edit_columns.as_slice().get(column).is_some_and(|c| c.generated)
                                    && !matches!(value, Value::Blob(_))
                                {
                                    if matches!(value, Value::Text(text) if text.len() > 65536) {
                                        self.error = Some("This value exceeds the 64 KiB inline editor limit. Use SQL to edit it; Copy full value preserves the complete text.".into());
                                        return;
                                    }
                                    edit = Some(CellEdit {
            bulk_rows: Vec::new(), bulk_changed: false, undo_initialized: false, insert_id: None,                                        advance: 0,                                        table: edit_table.clone(),
                                        focus: true,
                                        inspector: false,
                                        row: grid.rows[index].clone(),
                                        original_value: original_value.clone(),
                                        column: grid.columns[column].clone(),
                                        text: if matches!(value, Value::Null) {
                                            String::new()
                                        } else {
                                            db::display(value)
                                        },
                                        kind: match value {
                                            Value::Null => 0,
                                            Value::Integer(_) => 1,
                                            Value::Real(_) => 2,
                                            _ => 3,
                                        },
                                    });
                                }
                            }
                            self.restore_grid_keyboard_focus(&grid_focus, released || row.response().clicked(), edit.is_some());

                        });
                    });
                // The table's vertical ScrollArea consumes child scroll requests;
                // also forward the target to the enclosing horizontal ScrollArea.
                if let Some(rect) = horizontal_scroll_target { ui.scroll_to_rect(rect, None); }
                for (rect, clip) in selection_overlays { paint_active_cell(ui, rect, clip); }
                // TableBuilder applies drag/Fit geometry after the body callback.
                // Record the intent now, and capture only those columns' resulting
                // widths in the next frame. Layout changes alone are never saved.
                let resized: Vec<usize> = (0..grid.columns.len()).filter(|column| {
                    fit_columns || ui.ctx().read_response(table_state_id.with("resize_column").with(column + 1))
                        .is_some_and(|response| response.dragged() || response.double_clicked())
                }).collect();
                if !resized.is_empty() {
                    ui.ctx().data_mut(|data| data.insert_temp(resize_intent_id, resized));
                    ui.ctx().request_repaint();
                }
            });
        });
        if stored {
            let tab = &mut self.tabs[self.tab];
            tab.result_pages.viewport(&tab.grid, visible_rows, ui.ctx());
        }
        if let Some((quick, index)) = share_request {
            self.open_result_share(ui.ctx(), quick, Some(index));
        }
        // The empty portion of the grid still owns table keyboard shortcuts.
        // Child cells and inputs win hit testing, so this does not steal editing focus.
        if grid_focus.clicked() && self.edit.is_none()
            && !self.dialog_owns_workspace_shortcuts()
            && !egui::Popup::is_any_open(ui.ctx())
        {
            grid_focus.request_focus();
        }
        self.page_grid_shortcut(&grid_focus);
        let focused_row = self.row_selection.focused.filter(|i| *i < grid.rows.len()).unwrap_or(0);
        // A newly opened table may have no focused widget yet. Its grid owns
        // Select All in that case; an editor/search field or another focused
        // control keeps its own shortcut. Query views still require grid focus.
        let select_all_focused = grid_focus.has_focus()
            || (self.view == View::Data && ui.is_enabled()
                && ui.input(|input| input.focused)
                && ui.memory(|memory| memory.focused().is_none()));
        if self.select_all_rows_shortcut(&grid_focus.ctx, select_all_focused.then_some(focused_row)) {
            grid_focus.request_focus();
        }
        if let Some(index) = self.row_selection.focused.or(self.selected).filter(|i| *i < grid.rows.len() + insert_ids.len()) {
            self.navigate_rows_shortcut(&grid_focus, index, insert_ids.len());
        }
        if self.row_selection.focused.is_some_and(|i| i < grid.rows.len()) {
            self.copy_rows_shortcut(&grid_focus.ctx, grid_focus.has_focus());
            if self.row_delete_shortcut(&grid_focus.ctx, grid_focus.has_focus()) {
                bulk_delete = Some(true);
            }
        }
        if let Some((key, row)) = follow_relation {
            self.follow_foreign_key(&key, &grid.columns, &row);
            return;
        }
        if let Some(rule) = quick_filter {
            let mut rules = self.browse.filters.clone();
            if let Some(column) = &self.browse.filter_column { rules.push(db::filters::Filter { enabled: true, column: column.clone(), operator: "Contains".into(), value: self.browse.filter.clone() }); }
            rules.push(rule);
            self.filter_rules_table = self.browse.table.clone();
            self.filter_rules = rules.clone();
            self.filter_rules_original = rules.iter().cloned().map(Some).collect();
            self.filters_visible = true;
            self.apply_filter_rules(rules);
        }
        if let Some((action, column, index)) = menu_action {
            match action {
                "refresh" => self.refresh_current_view(),
                "json" => self.open_json_editor(index, column),
                "date" => self.open_date_picker(index, column),
                "add" => self.add_insert(),
                #[cfg(not(target_arch = "wasm32"))]
                "import" => self.preview_csv_dialog(ui.ctx()),
                #[cfg(not(target_arch = "wasm32"))]
                "export_csv" => self.file_dialog(ui.ctx(), true),
                #[cfg(not(target_arch = "wasm32"))]
                "export_json" => self.json_export_dialog(ui.ctx()),
                "duplicate" => {
                    let indices = self.row_selection.copy_indices(index);
                    for index in indices { self.selected = Some(index); self.duplicate_selected(); }
                }
                _ => {
                    if self.finish_cell_edit() {
                        self.inspector = true;
                        if action == "paste" { self.selected = self.row_selection.click(index, false, false, None); }
                        let multiple = self.row_selection.rows.len() > 1;
                        if multiple { self.start_bulk_edit(column); }
                        else if editable && !edit_columns.as_slice().get(column).is_some_and(|c| c.generated) && !matches!(grid.rows[index][column], Value::Blob(_)) {
                            let original = &grid.rows[index][column];
                            let value = self
                                .changes
                                .iter()
                                .find_map(|change| match change {
                                    Change::Cell {
                                        table,
                                        column: name,
                                        original: source,
                                        value,
                                        original_columns,
                                    } if original_columns
                                        .as_ref()
                                        .is_none_or(|names| names == &grid.columns)
                                        && table == edit_table.as_str()
                                        && name == &grid.columns[column]
                                        && source == &grid.rows[index] =>
                                    {
                                        Some(value)
                                    }
                                    _ => None,
                                })
                                .unwrap_or(original);
                            if !matches!(value, Value::Text(t) if t.len() > 65536) {
                                self.edit = Some(CellEdit { bulk_rows: Vec::new(), bulk_changed: false, undo_initialized: false, insert_id: None, advance: 0, table: edit_table.clone(), row: grid.rows[index].clone(), original_value: original.clone(), column: grid.columns[column].clone(), text: if matches!(value, Value::Null) { String::new() } else { db::display(value) }, kind: match value { Value::Null => 0, Value::Integer(_) => 1, Value::Real(_) => 2, _ => 3 }, focus: true, inspector: true });
                            }
                        }
                        if matches!(action, "null" | "empty" | "now") {
                            let now = (action == "now")
                                .then(|| {
                                    self.edit_columns()
                                        .get(column)
                                        .and_then(|c| crate::date_picker::kind(&c.data_type))
                                })
                                .flatten()
                                .map(crate::date_picker::now_text);
                            if let Some(edit) = &mut self.edit {
                                edit.text = now.unwrap_or_default();
                                edit.kind = if action == "null" { 0 } else { 3 };
                                edit.bulk_changed = true;
                            }
                            self.finish_cell_edit();
                        } else if action.starts_with("paste") && self.edit.is_some() {
                            self.paste_requested = true;
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                        }
                    }
                }
            }
        }
        if let Some(order) = explicit_sort {
            if self.finish_cell_edit() {
                self.browse.sort = order;
                self.browse.offset = 0;
                self.refresh();
            }
        } else if let Some(column) = sort
            && self.finish_cell_edit()
        {
            self.browse.cycle_sort(column);
            self.refresh();
        }
        if finish && self.finish_cell_edit() && self.edit.is_none() {
            // Replace the retired TextEdit's hit-test region even when focus
            // moved to another input. Otherwise the next click can hit it.
            ui.ctx().request_repaint();
            if ui.memory(|memory| memory.focused().is_none() || memory.has_focus(grid_focus.id)) {
                // Enter/blur stages the value after row rendering, so the row's
                // release handler could not restore focus while the editor existed.
                // Leave focus alone when the user moved into another input.
                grid_focus.request_focus();
                ui.memory_mut(|memory| {
                    memory.set_focus_lock_filter(
                        grid_focus.id,
                        egui::EventFilter {
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            tab: true,
                            ..Default::default()
                        },
                    )
                });
            }
        }
        if edit.is_some() && self.finish_cell_edit() {
            self.edit = edit;
        }
        if let Some(deleted) = bulk_delete {
            self.set_selected_rows_deleted(deleted);
        }
        if let Some((index, row, deleting)) = row_action
            && self.finish_cell_edit()
        {
            toggle_row_deletion(&mut self.changes, &edit_table, row);
            self.record_changes();
            self.review = None;
            self.row_selection.clear();
            self.selected = if deleting {
                Some(index)
            } else {
                (index + 1 < grid.rows.len()).then_some(index + 1)
            };
        }
        if cell_action.is_some() && self.finish_cell_edit() {
            self.edit = cell_action;
            self.finish_cell_edit();
        }
        if empty_body_double_click && menu_can_insert
            && !self.dialog_owns_workspace_shortcuts()
            && !egui::Popup::is_any_open(ui.ctx())
        {
            self.add_insert();
        }
    }

    fn column_inspector(&mut self, ui: &mut egui::Ui) {
        let schema_editable = self.supports_schema_changes();
        ui.spacing_mut().item_spacing.y = 3.0;
        let Some(index) = self.selected_column else {
            ui.label("Select a column to inspect its properties.");
            return;
        };
        let Some(column) = self.columns.get(index) else {
            return;
        };
        let pending_name = self.changes.iter().find_map(|change| match change {
            Change::RenameColumn { table, from, to }
                if table == &self.browse.table && from == &column.name =>
            {
                Some(to.as_str())
            }
            _ => None,
        });
        let (preview, has_changes) = column_preview(column, &self.browse.table, &self.changes);
        let dropped = self.column_drop_staged(&column.name);
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (label, value) in [
                ("Ordinal position", (index + 1).to_string()),
                (
                    "Column name",
                    pending_name.unwrap_or(&column.name).to_owned(),
                ),
                ("Data type", preview.data_type.clone()),
                (
                    "Nullable",
                    if preview.not_null || preview.pk {
                        "NO"
                    } else {
                        "YES"
                    }
                    .into(),
                ),
                (
                    "Default",
                    if preview.default.is_empty() {
                        "No default".into()
                    } else {
                        preview.default.clone()
                    },
                ),
                ("Primary key", if column.pk { "YES" } else { "NO" }.into()),
                (
                    "Generated",
                    if column.generated { "YES" } else { "NO" }.into(),
                ),
            ] {
                compact_property(ui, label, &value);
            }
            if has_changes {
                ui.label(RichText::new(format!("Changes staged · {} to review", crate::icons::shortcut(ui.ctx(), false, "S"))).color(Color32::from_rgb(210,150,50)));
            }
            if ui.add_enabled(schema_editable && !self.safe && self.pending.is_none() && !dropped,egui::Button::new("Edit properties…")).on_disabled_hover_text("Revert the drop to edit this column").clicked() {
                self.alter_column = alter_draft(&self.browse.table, &self.columns, &self.changes, &column.name);
            }

            if ui
                .add_enabled(
                    schema_editable && !self.safe && self.pending.is_none() && !dropped,
                    egui::Button::new("Rename column…"),
                )
                .on_disabled_hover_text("Revert the drop to edit this column")
                .clicked()
            {
                self.rename_inline = false;
                self.rename = Some((
                    column.name.clone(),
                    pending_name.unwrap_or(&column.name).into(),
                ));
            }
        });
    }

    fn index_droppable(&self, index: &db::Index) -> bool {
        self.supports_schema_changes() && !self.safe && self.pending.is_none()
            && matches!(index.origin.as_str(), "c" | "k") && !self.index_drop_staged(&index.name)
    }

    fn index_editable(&self, index: &db::Index) -> bool {
        self.supports_schema_changes() && !self.safe && self.pending.is_none() && !self.index_drop_staged(&index.name)
            && index.origin == "c"
            // Only the MySQL driver marks prefix/descending/expression keys as "k".
            && matches!(self.engine.as_str(), "MySQL" | "MariaDB")
            && index.columns.iter().all(|name| self.columns.iter().any(|column| &column.name == name))
    }

    fn edit_index_draft(&self, index: &db::Index) -> IndexDraft {
        IndexDraft { table: self.browse.table.clone(), name: index.name.clone(),
            available_columns: self.columns.iter().map(|c| c.name.clone()).collect(),
            keys: index.columns.iter().map(|name| (name.clone(), false)).collect(),
            unique: index.unique, replaces: Some(index.name.clone()) }
    }

    fn stage_index_drop(&mut self, name: String) {
        if self.table_change_blocks_edits() { return; }
        self.changes.push(Change::DropIndex { table: self.browse.table.clone(), name });
        self.record_changes();
        self.review = None;
    }

    fn index_view(&mut self, ui: &mut egui::Ui) {
        ui.style_mut().interaction.selectable_labels = false;
        let schema_editable = self.supports_schema_changes();
        egui::Frame::new().fill(ui.visuals().panel_fill)
            .inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = 26.0;
            let count = self.indexes.len();
            ui.label(RichText::new(format!("{count} {}", if count == 1 { "index" } else { "indexes" })).weak());
            if ui.add_enabled(schema_editable && !self.safe && self.pending.is_none() && !self.columns.is_empty(),egui::Button::new("+ Index").min_size(egui::vec2(78.0, 26.0)).corner_radius(7)).clicked() {
                let first = self.columns[0].name.clone();
                self.index_draft = Some(IndexDraft {table:self.browse.table.clone(),name:format!("{}_{}_idx",self.current_table_name(),first),available_columns:self.columns.iter().map(|c|c.name.clone()).collect(),keys:vec![(first,false)],unique:false,replaces:None});
            }
            if let Some(index) = self.selected_index.and_then(|i|self.indexes.get(i)).cloned() {
                let staged = self.index_drop_staged(&index.name);
                let ready = schema_editable && !self.safe && self.pending.is_none() && !staged;
                // "k": MySQL keys with prefixes, expressions or FULLTEXT/SPATIAL can be dropped, not re-created here.
                let droppable: Vec<String> = self.selected_indexes.iter().filter_map(|i| self.indexes.get(*i))
                    .filter(|index| matches!(index.origin.as_str(), "c" | "k") && !self.index_drop_staged(&index.name))
                    .map(|index| index.name.clone()).collect();
                let hover = format!("Stage removal of {} {}; review in the Changes tab", droppable.len(), if droppable.len() == 1 { "index" } else { "indexes" });
                if ui.add_enabled(schema_editable && !self.safe && self.pending.is_none() && !droppable.is_empty(),egui::Button::new("− Index").min_size(egui::vec2(78.0, 26.0)).corner_radius(7)).on_hover_text(hover).clicked() {
                    let droppable = if self.table_change_blocks_edits() { Vec::new() } else { droppable };
                    for name in droppable { self.changes.push(Change::DropIndex {table:self.browse.table.clone(),name}); }
                    self.record_changes(); self.review=None;
                }
                let editable = ready && self.selected_indexes.len() == 1 && self.index_editable(&index);
                let hint = if editable { "Change columns, order or uniqueness; review with Review & apply… in the Changes tab".to_string() }
                    else { "Only plain column indexes can be edited here. Use SQL for prefix, expression or full-text indexes.".into() };
                if ui.add_enabled(editable, egui::Button::new("Edit index…").min_size(egui::vec2(96.0, 26.0)).corner_radius(7)).on_hover_text(hint).on_disabled_hover_text("Only plain column indexes can be edited here.").clicked() {
                    self.index_draft = Some(self.edit_index_draft(&index));
                }
                if staged {ui.label(RichText::new("Removal staged").color(Color32::from_rgb(210,150,50)));}
            }
        });
        });
        self.pending_changes_bar(ui);
        // Staged state per real row; staged creates are shown after the real rows.
        let table = self.browse.table.clone();
        // name -> (change positions, is an edit pair)
        let mut states: std::collections::HashMap<String, (Vec<usize>, bool)> = Default::default();
        let mut pending_rows: Vec<(Vec<usize>, String, String, bool)> = Vec::new();
        for group in self.structure_change_groups() {
            match group.iter().map(|i| &self.changes[*i]).collect::<Vec<_>>()[..] {
                [Change::DropIndex { name, .. }, Change::CreateIndex { .. }] => { states.insert(name.clone(), (group.clone(), true)); }
                [Change::DropIndex { name, .. }] => { states.insert(name.clone(), (group.clone(), false)); }
                [Change::CreateIndex { name, columns, unique, .. }] => pending_rows.push((group.clone(), format!("+ {name}"),
                    columns.iter().map(|(c, desc)| if *desc { format!("{c} DESC") } else { c.clone() }).collect::<Vec<_>>().join(", "), *unique)),
                _ => {}
            }
        }
        let real_rows = self.indexes.len();
        let error_color = ui.visuals().error_fg_color;
        let mut revert: Option<Vec<usize>> = None;
        if self.indexes.is_empty() && pending_rows.is_empty() {
            ui.label(if self.engine == "SQLite" { "This table has no separate indexes. SQLite rowid primary keys do not create a separate index." } else { "This table has no indexes." });
            return;
        }
        ui.scope(|ui| {
            // Overlay the scrollbar instead of reserving an empty rail beside short lists.
            ui.spacing_mut().scroll.floating = true;
            ui.spacing_mut().scroll.floating_allocated_width = 0.0;
            egui::ScrollArea::horizontal()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    TableBuilder::new(ui)
                        .id_salt(("indexes", self.active_table_tab, &table))
                        .striped(true)
                        .resizable(true)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .sense(egui::Sense::click())
                        .column(TableColumn::initial(240.0).at_least(80.0).clip(true))
                        .column(TableColumn::initial(260.0).at_least(80.0).clip(true))
                        .column(TableColumn::initial(76.0).at_least(60.0).clip(true))
                        .column(TableColumn::initial(120.0).at_least(80.0).clip(true))
                        .column(TableColumn::remainder().at_least(76.0).clip(true))
                        .header(25.0, |mut row| {
                            for title in ["Name", "Columns", "Unique", "Origin", "Partial"] {
                                row.col(|ui| {
                                    index_cell(ui, RichText::new(title).strong());
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(24.0, real_rows + pending_rows.len(), |mut row| {
                                let i = row.index();
                                let (name, columns, unique, origin, partial, color, strike, group) = if let Some(index) = self.indexes.get(i) {
                                    let state = states.get(&index.name);
                                    let kind = match index.origin.as_str() { "pk" => "Primary key", "u" => "Constraint", _ => "Index" };
                                    let (color, origin) = match state {
                                        Some((_, true)) => (Some(Color32::from_rgb(210, 150, 50)), "Modified"),
                                        Some((_, false)) => (Some(error_color), kind),
                                        None => (None, kind),
                                    };
                                    (index.name.clone(), index.columns.join(", "), index.unique, origin, index.partial, color, matches!(state, Some((_, false))), state.map(|(g, _)| g.clone()))
                                } else {
                                    let (group, name, columns, unique) = &pending_rows[i - real_rows];
                                    (name.clone(), columns.clone(), *unique, "Pending", false, Some(Color32::from_rgb(90, 170, 90)), false, Some(group.clone()))
                                };
                                row.set_hovered(false);
                                row.set_selected(self.selected_indexes.contains(&i));
                                let styled = |text: RichText| {
                                    let text = if let Some(color) = color { text.color(color) } else { text };
                                    if strike { text.strikethrough() } else { text }
                                };
                                row.col(|ui| { index_cell(ui, styled(RichText::new(&name).monospace())); });
                                row.col(|ui| { index_cell(ui, styled(RichText::new(&columns).monospace())); });
                                row.col(|ui| { index_cell(ui, styled(RichText::new(if unique { "YES" } else { "NO" }))); });
                                row.col(|ui| { index_cell(ui, styled(RichText::new(origin))); });
                                row.col(|ui| { index_cell(ui, styled(RichText::new(if partial { "YES" } else { "NO" }))); });
                                let response = row.response();
                                if i < real_rows && primary_pressed(&response) {
                                    let modifiers = response.ctx.input(|input| input.modifiers);
                                    if modifiers.command {
                                        if !self.selected_indexes.remove(&i) { self.selected_indexes.insert(i); }
                                        // The anchor always names a selected row, so the toolbar and inspector follow the set.
                                        self.selected_index = if self.selected_indexes.contains(&i) { Some(i) } else { self.selected_indexes.last().copied() };
                                    } else if modifiers.shift {
                                        let anchor = *self.selected_index.get_or_insert(i);
                                        self.selected_indexes = (anchor.min(i)..=anchor.max(i)).collect();
                                    } else {
                                        self.selected_indexes = [i].into();
                                        self.selected_index = Some(i);
                                    }
                                }
                                if let Some(group) = group {
                                    response.context_menu(|ui| {
                                        if ui.button("Revert change").clicked() { revert = Some(group); ui.close(); }
                                    });
                                }
                            });
                        });
                });
        });
        if let Some(group) = revert {
            // Highest first so earlier positions stay valid.
            for index in group.iter().rev() { self.changes.remove(*index); }
            self.record_changes();
            self.review = None;
        }
    }

    /// Whether the Changes tab lists this change: structure changes of the open table, and
    /// table-level changes (create, rename) of any table, since a new table is never open.
    /// A staged create or rename is applied on its own: other edits must wait for it.
    fn table_change_blocks_edits(&mut self) -> bool {
        let blocked = self.changes.iter().any(Change::is_table_change);
        if blocked {
            self.error = Some("A table is being created or renamed. Apply or discard that change before editing columns or indexes.".into());
        }
        blocked
    }

    /// Only structure changes of one kind are staged, so the batch can be applied on its own.
    fn structure_batch_separate(&self) -> bool {
        self.changes.iter().all(|change| self.listed_structure_change(change))
            && (!self.changes.iter().any(Change::is_table_change) || self.changes.iter().all(Change::is_table_change))
    }

    fn listed_structure_change(&self, change: &Change) -> bool {
        describe_change(change).is_some() && (change.table() == self.browse.table || change.is_table_change())
    }

    /// Staged structure changes of the current table, as the change positions each stands for:
    /// an index edit is DropIndex immediately followed by CreateIndex on the same table, one change.
    /// Other tables' create/rename changes follow, in staging order.
    fn structure_change_groups(&self) -> Vec<Vec<usize>> {
        let mut groups = Vec::new();
        let mut skip = None;
        for (index, change) in self.changes.iter().enumerate() {
            if skip == Some(index) || !self.listed_structure_change(change) { continue; }
            if let Change::DropIndex { table, .. } = change
                && let Some(Change::CreateIndex { table: next, .. }) = self.changes.get(index + 1)
                && next == table
            {
                groups.push(vec![index, index + 1]);
                skip = Some(index + 1);
            } else {
                groups.push(vec![index]);
            }
        }
        // Stable: the open table's own changes keep their order and come first.
        groups.sort_by_key(|group| self.changes[group[0]].table() != self.browse.table);
        groups
    }

    fn column_drop_staged(&self, name: &str) -> bool {
        self.changes.iter().any(|c| matches!(c, Change::DropColumn { table, column } if table == &self.browse.table && column == name))
    }

    fn index_drop_staged(&self, name: &str) -> bool {
        self.changes.iter().any(|c| matches!(c, Change::DropIndex { table, name: n } if table == &self.browse.table && n == name))
    }

    /// One line: how many structure changes are staged for this table, and a way to review them.
    fn pending_changes_bar(&mut self, ui: &mut egui::Ui) {
        let count = self.structure_change_groups().iter().filter(|group| self.changes[group[0]].table() == self.browse.table).count();
        if count == 0 { return; }
        egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(format!("{count} pending change{}", if count == 1 { "" } else { "s" }));
                if ui.button("View changes").clicked() { self.change_table_view(View::Changes); }
            });
        });
    }

    /// Lists the current table's staged structure changes. Nothing runs until the
    /// user reviews and applies; each change can be removed on its own.
    fn staged_structure_panel(&mut self, ui: &mut egui::Ui) {
        // Rows hold the change indexes they stand for: an index edit is staged as
        // DropIndex + CreateIndex and must be shown and unstaged as one change.
        let staged: Vec<(Vec<usize>, String)> = self.structure_change_groups().into_iter().filter_map(|group| {
            let text = match group.as_slice() {
                [drop, create] => {
                    let Change::DropIndex { name, .. } = &self.changes[*drop] else { return None };
                    format!("Edit index {name}: {}", describe_change(&self.changes[*create]).unwrap_or_default())
                }
                [one] => describe_change(&self.changes[*one])?,
                _ => return None,
            };
            Some((group, text))
        }).collect();
        if staged.is_empty() { return; }
        let idle = self.pending.is_none();
        // Structure changes are reviewed and applied on their own: MySQL commits DDL
        // immediately, so a batch must not carry other tables' or row edits.
        let separate = self.structure_batch_separate();
        let (mut remove, mut discard, mut apply, mut preview) = (None, false, false, false);
        let current = self.table_structure_changes();
        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(8)
            .inner_margin(10)
            .outer_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let count = staged.len();
                    ui.strong(format!("{count} staged structure change{}", if count == 1 { "" } else { "s" }));
                    ui.weak("· nothing runs until you review and apply");
                });
                ui.add_space(4.0);
                let mut other_tables = false;
                for (indexes, text) in &staged {
                    if !other_tables && self.changes[indexes[0]].table() != self.browse.table {
                        other_tables = true;
                        ui.add_space(2.0);
                        ui.weak("Other tables");
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("•").color(Color32::from_rgb(210, 150, 50)));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add_enabled(idle, egui::Button::new("Remove")).on_hover_text("Unstage this change").clicked() {
                                remove = Some(indexes.clone());
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.add(egui::Label::new(text.as_str()).truncate()).on_hover_text(text);
                            });
                        });
                    });
                }
                ui.add_space(4.0);
                ui.separator();
                // A fixed height: a right-to-left layout in a top-down Ui otherwise takes all remaining height.
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), crate::controls::BUTTON_HEIGHT), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let height = crate::controls::BUTTON_HEIGHT;
                    apply = ui.add_enabled(idle && !self.safe && separate, crate::controls::primary_button(ui, "Review & apply…").min_size(egui::vec2(130.0, height)))
                        .on_hover_text("Show the exact SQL first; nothing runs until you confirm it")
                        .on_disabled_hover_text(if self.safe { "Turn off Safe mode to apply structure changes." }
                            else { "Save or discard the other staged edits first: structure changes are applied on their own." })
                        .clicked();
                    discard = ui.add_enabled(idle, egui::Button::new("Discard all").min_size(egui::vec2(96.0, height)))
                        .on_hover_text("Unstage every structure change listed here").clicked();
                    preview = ui.add_enabled(idle, egui::Button::new("Preview SQL").min_size(egui::vec2(104.0, height)))
                        .on_hover_text("Show the SQL for these changes without applying anything").clicked();
                });
                self.show_changes_preview(ui, &current, "changes-sql-preview", 200.0, true);
            });
        if let Some(indexes) = &remove {
            // Highest first so earlier positions stay valid.
            for index in indexes.iter().rev() { self.changes.remove(*index); }
        } else if discard {
            let listed: Vec<bool> = self.changes.iter().map(|change| self.listed_structure_change(change)).collect();
            let mut position = 0;
            self.changes.retain(|_| { position += 1; !listed[position - 1] });
        }
        if remove.is_some() || discard {
            self.record_changes();
            self.review = None;
        }
        // Preview, never save: the SQL review must open even in Silent protection mode.
        if apply { self.preview_changes(); }
        if preview {
            self.changes_preview_error = None;
            self.dispatch(Command::Plan(current.clone()), Pending::PlanPreview(current));
        }
    }

    /// The structure changes the Changes tab lists (see `listed_structure_change`), in staging order.
    fn table_structure_changes(&self) -> Vec<Change> {
        self.changes.iter().filter(|c| self.listed_structure_change(c)).cloned().collect()
    }

    fn changes_view(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().id_salt("changes-view").auto_shrink([false, false]).show(ui, |ui| {
            self.staged_structure_panel(ui);
            let rows = self.changes.iter().filter(|c| c.table() == self.browse.table && describe_change(c).is_none()).count();
            if rows > 0 {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.weak(format!("{rows} row edits staged · review them from the Data view"));
                });
            } else if self.table_structure_changes().is_empty() {
                ui.add_space(12.0);
                ui.horizontal(|ui| { ui.add_space(10.0); ui.weak("No staged changes for this table."); });
            }
        });
    }

    /// Opens the JSON editor for a grid cell, read-only when it cannot be edited.
    fn open_json_editor(&mut self, row: usize, column: usize) {
        if !self.finish_cell_edit() {
            return;
        }
        let grid = self.grid();
        let (Some(values), Some(name)) = (grid.rows.get(row), grid.columns.get(column)) else {
            return;
        };
        let table = self.staged_table().unwrap_or_default().to_owned();
        let original = values[column].clone();
        let current = self
            .changes
            .iter()
            .find_map(|change| match change {
                Change::Cell {
                    table: t,
                    column: c,
                    original: o,
                    value,
                    original_columns,
                } if original_columns
                    .as_ref()
                    .is_none_or(|names| names == &grid.columns)
                    && !table.is_empty()
                    && *t == table
                    && c == name
                    && o == values =>
                {
                    Some(value.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| original.clone());
        let metadata = self.edit_columns().get(column);
        let writable = self.can_edit_rows()
            && !table.is_empty()
            && !row_is_deleted(&self.changes, &table, values)
            && metadata.is_some_and(|c| !c.generated)
            && matches!(current, Value::Text(_) | Value::Null);
        let strict = metadata.is_some_and(|c| crate::json_editor::is_json_type(&c.data_type));
        let nullable = metadata.is_some_and(|c| !c.not_null);
        let target = crate::json_editor::Target { table, row: values.clone(), column: name.clone(), original };
        self.json_editor = Some(crate::json_editor::JsonEditor::new(target, &current, writable, nullable, strict));
    }

    fn json_window(&mut self, ctx: &egui::Context) {
        let Some(editor) = self.json_editor.as_mut() else {
            return;
        };
        match editor.show(ctx) {
            crate::json_editor::Outcome::Open => {}
            crate::json_editor::Outcome::Close => self.json_editor = None,
            crate::json_editor::Outcome::Apply(value) => self.stage_json(value),
        }
    }

    fn stage_json(&mut self, value: Value) {
        if let Some(editor) = self.json_editor.take() {
            self.stage_picked_value(editor.target, value, "JSON value");
        }
    }

    /// Opens the calendar picker for a date/time cell the user can edit.
    fn open_date_picker(&mut self, row: usize, column: usize) {
        if !self.finish_cell_edit() {
            return;
        }
        let grid = self.grid();
        let (Some(values), Some(name)) = (grid.rows.get(row), grid.columns.get(column)) else {
            return;
        };
        let Some(metadata) = self.edit_columns().get(column) else {
            return;
        };
        let Some(kind) = crate::date_picker::kind(&metadata.data_type) else {
            return;
        };
        let (nullable, generated) = (!metadata.not_null, metadata.generated);
        let Some(table) = self.staged_table().map(str::to_owned) else {
            return;
        };
        let original = values[column].clone();
        let current = self
            .changes
            .iter()
            .find_map(|change| match change {
                Change::Cell {
                    table: t,
                    column: c,
                    original: o,
                    value,
                    original_columns,
                } if original_columns
                    .as_ref()
                    .is_none_or(|names| names == &grid.columns)
                    && *t == table
                    && c == name
                    && o == values =>
                {
                    Some(value.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| original.clone());
        if !self.can_edit_rows()
            || generated
            || row_is_deleted(&self.changes, &table, values)
            || !matches!(current, Value::Text(_) | Value::Null)
        {
            return;
        }
        let target = crate::json_editor::Target { table, row: values.clone(), column: name.clone(), original };
        self.date_picker = Some(crate::date_picker::DatePicker::new(target, &current, kind, nullable));
    }

    fn date_window(&mut self, ctx: &egui::Context) {
        let Some(picker) = self.date_picker.as_mut() else {
            return;
        };
        match picker.show(ctx) {
            crate::date_picker::Outcome::Open => {}
            crate::date_picker::Outcome::Close => self.date_picker = None,
            crate::date_picker::Outcome::Apply(value) => {
                if let Some(picker) = self.date_picker.take() {
                    self.stage_picked_value(picker.target, value, "Date");
                }
            }
        }
    }

    fn stage_picked_value(&mut self, target: crate::json_editor::Target, value: Value, what: &str) {
        // The target was captured on open; refuse if editing state changed since.
        if !self.can_edit_rows() || self.staged_table() != Some(target.table.as_str()) {
            self.error = Some("This result can no longer be edited. Reopen the editor from the grid.".into());
            return;
        }
        let edit = CellEdit {
            bulk_rows: Vec::new(), bulk_changed: true, undo_initialized: false, insert_id: None, advance: 0,
            table: target.table, row: target.row, original_value: target.original,
            column: target.column, text: String::new(), kind: 3, focus: false, inspector: false,
        };
        let names = (self.view == View::Query).then(|| {
            self.edit_columns()
                .iter()
                .map(|column| column.name.clone())
                .collect()
        });
        stage_cell_value_with_columns(&mut self.changes, edit, value, names);
        self.record_changes();
        self.review = None;
        self.status = format!("{what} staged · save to apply");
    }

    fn ddl_window(&mut self, ctx: &egui::Context) {
        let Some((name, sql)) = self.ddl_preview.as_ref() else { return; };
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("table-ddl")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(240.0, 760.0));
            ui.horizontal(|ui| {
                ui.strong("Table definition");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.button("Close").clicked();
                    if clipboard_button(ui).clicked() {
                        ui.ctx().copy_text(sql.clone());
                    }
                });
            });
            ui.add(egui::Label::new(RichText::new(name).weak()).truncate());
            ui.separator();
            egui::ScrollArea::both()
                .max_height((ctx.content_rect().height() - 160.0).max(100.0))
                .show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(sql).monospace()).selectable(true));
                });
        });
        if close || modal.should_close() {
            self.ddl_preview = None;
        }
    }

    fn structure(&mut self, ui: &mut egui::Ui) {
        ui.style_mut().interaction.selectable_labels = false;
        // A new search changes which rows are shown, so a selection made before it no longer applies.
        if self.structure_search != self.structure_search_seen {
            self.structure_search_seen = self.structure_search.clone();
            self.selected_columns.clear();
            self.selected_column = None;
        }
        let search = self.structure_search.to_lowercase();
        let visible: Vec<usize> = crate::search::Query::new(&search)
            .ranked(self.columns.iter().enumerate(), |(_, column)| (&column.name, ""))
            .into_iter().map(|(index, _)| index).collect();
        let schema_editable = self.supports_schema_changes();
        egui::Frame::new().fill(ui.visuals().panel_fill)
            .inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add_enabled(self.pending.is_none(), egui::Button::new("Show DDL")
                            .min_size(egui::vec2(82.0, 26.0)).corner_radius(7.0))
                            .on_hover_text("View the database definition").clicked() {
                            self.dispatch(Command::Definition(self.browse.table.clone()), Pending::Export);
                        }
                        let width = ui.available_width();
                        ui.allocate_ui_with_layout(egui::vec2(width, 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let droppable: Vec<String> = self.selected_columns.iter().filter(|i| visible.contains(i)).filter_map(|i| self.columns.get(*i))
                                .filter(|column| !self.column_drop_staged(&column.name)).map(|column| column.name.clone()).collect();
                            let sqlite = self.engine == "SQLite";
                            let has_pk = self.selected_columns.iter().filter(|i| visible.contains(i)).filter_map(|i| self.columns.get(*i)).any(|column| column.pk);
                            let hover = format!("Stage removal of {} {}; review in the Changes tab", droppable.len(), if droppable.len() == 1 { "column" } else { "columns" });
                            if ui.add_enabled(schema_editable && !sqlite && !has_pk && !self.safe && self.pending.is_none() && !droppable.is_empty(), egui::Button::new("− Column").min_size(egui::vec2(86.0, 26.0)).corner_radius(7.0))
                                .on_hover_text(hover)
                                .on_disabled_hover_text(if sqlite { "Dropping columns is not supported for SQLite yet" } else if has_pk { "Primary key columns cannot be dropped here. Use SQL." } else { "Select columns to remove" })
                                .clicked()
                            {
                                let droppable = if self.table_change_blocks_edits() { Vec::new() } else { droppable };
                                for name in droppable {
                                    // The drop replaces any staged edit of that column.
                                    self.changes.retain(|change| !matches!(change, Change::RenameColumn { table, from, .. } if table == &self.browse.table && from == &name)
                                        && !matches!(change, Change::AlterColumn { table, column, .. } if table == &self.browse.table && column == &name));
                                    self.changes.push(Change::DropColumn { table: self.browse.table.clone(), column: name });
                                }
                                self.record_changes();
                                self.review = None;
                            }
                            sidebar_search(ui, &mut self.structure_search, "Search for column…");
                        });
                    });
                });
            });
        self.pending_changes_bar(ui);
        let mut set_nullability = None;
        let mut revert: Option<Vec<usize>> = None;
        let table_name = self.browse.table.clone();
        // Change positions per loaded column (rename, edit, drop); staged additions follow the real rows.
        let column_changes = |name: &str| -> Vec<usize> {
            self.changes.iter().enumerate().filter(|(_, change)| match change {
                Change::RenameColumn { table, from: column, .. } | Change::AlterColumn { table, column, .. } | Change::DropColumn { table, column } => table == &table_name && column == name,
                _ => false,
            }).map(|(position, _)| position).collect()
        };
        let pending_adds: Vec<(usize, db::ColumnDefinition)> = self.changes.iter().enumerate().filter_map(|(position, change)| match change {
            Change::AddColumn { table, definition } if table == &table_name => Some((position, definition.clone())),
            _ => None,
        }).collect();
        let error_color = ui.visuals().error_fg_color;
        let mut start_rename = None;
        let mut finish_rename = false;
        let mut cancel_rename = false;
        egui::ScrollArea::horizontal().show(ui, |ui| {
            TableBuilder::new(ui)
                .id_salt(("structure-grid", self.active_table_tab, &self.browse.table))
                .striped(false)
                .auto_shrink([false, false])
                .min_scrolled_height(0.0)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .sense(egui::Sense::click())
                .column(TableColumn::exact(38.0).clip(true))
                .column(TableColumn::initial(200.0).at_least(80.0).clip(true))
                .column(TableColumn::initial(200.0).at_least(80.0).clip(true))
                .column(TableColumn::initial(90.0).at_least(70.0).clip(true))
                .column(TableColumn::initial(240.0).at_least(80.0).clip(true))
                .column(TableColumn::initial(130.0).at_least(80.0).clip(true))
                .header(25.0, |mut row| {
                    row.col(paint_grid_corner);
                    for title in ["Column name", "Data type", "Nullable", "Default", "Key"] {
                        row.col(|ui| {
                            schema_cell(ui, RichText::new(title).strong());
                        });
                    }
                })
                .body(|mut body| {
                    let widths = body.widths().to_vec();
                    paint_grid_backdrop(body.ui_mut(), &widths);
                    let table_clip = body.ui_mut().clip_rect();
                    body.rows(22.0, visible.len() + pending_adds.len(), |mut row| {
                        if row.index() >= visible.len() {
                            let (position, definition) = &pending_adds[row.index() - visible.len()];
                            row.set_hovered(false);
                            row.set_selected(false);
                            let green = Color32::from_rgb(90, 170, 90);
                            let default = definition.default.as_ref().map(db::display).unwrap_or_default();
                            row.col(|ui| paint_row_number(ui, "+"));
                            for text in [format!("+ {}", definition.name), definition.data_type.clone(), (if definition.not_null { "NO" } else { "YES" }).into(), default, String::new()] {
                                row.col(|ui| { schema_cell(ui, RichText::new(text).monospace().color(green)); });
                            }
                            row.response().context_menu(|ui| {
                                if ui.button("Revert change").clicked() { revert = Some(vec![*position]); ui.close(); }
                            });
                            return;
                        }
                        let index = visible[row.index()];
                        row.set_hovered(false);
                        row.set_selected(false);
                        let group = column_changes(&self.columns[index].name);
                        let dropped = group.iter().any(|position| matches!(self.changes[*position], Change::DropColumn { .. }));
                        let column = &self.columns[index];
                        let (preview, changed) =
                            column_preview(column, &self.browse.table, &self.changes);
                        row.col(|ui| {
                            paint_row_number(ui, &(index + 1).to_string());
                        });
                        row.set_selected(self.selected_columns.contains(&index) || self.selected_column == Some(index));
                        let (_, response) = row.col(|ui| {
                            let pending_name =
                                self.changes.iter().find_map(|change| match change {
                                    Change::RenameColumn { table, from, to }
                                        if table == &self.browse.table && from == &column.name =>
                                    {
                                        Some(to)
                                    }
                                    _ => None,
                                });
                            if self.rename_inline
                                && self
                                    .rename
                                    .as_ref()
                                    .is_some_and(|(from, _)| from == &column.name)
                            {
                                paint_cell_background(ui, table_clip, pending_fill(ui));
                                let editor_id = ui.id().with("column-name-editor");
                                cancel_rename |= ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                                });
                                let (_, to) = self.rename.as_mut().unwrap();
                                let response = ui.add(
                                    TextEdit::singleline(to)
                                        .id(editor_id)
                                        .font(egui::TextStyle::Monospace)
                                        .frame(false)
                                        .desired_width(f32::INFINITY),
                                );
                                if self.rename_focus {
                                    response.request_focus();
                                    self.rename_focus = false;
                                } else {
                                    finish_rename |= response.lost_focus();
                                }
                                return;
                            }
                            if pending_name.is_some() {
                                paint_cell_background(ui, table_clip, pending_fill(ui));
                            }
                            let label = pending_name.map_or_else(|| column.name.clone(), |to| format!("{} → {to}", column.name));
                            let mut text = RichText::new(label).monospace();
                            if dropped {
                                text = text.color(error_color).strikethrough();
                            } else if !group.is_empty() {
                                text = text.color(Color32::from_rgb(210, 150, 50));
                            }
                            schema_cell(ui, text);
                        });
                        if same_target_double_click(&response, egui::Id::new(("structure-name", &self.browse.table, index)))
                            && schema_editable
                            && !self.safe
                            && self.pending.is_none()
                            && !dropped
                        {
                            start_rename = Some((
                                column.name.clone(),
                                self.changes
                                    .iter()
                                    .find_map(|change| match change {
                                        Change::RenameColumn { table, from, to }
                                            if table == &self.browse.table
                                                && from == &column.name =>
                                        {
                                            Some(to.clone())
                                        }
                                        _ => None,
                                    })
                                    .unwrap_or_else(|| column.name.clone()),
                            ));
                        }
                        row.col(|ui| {
                            let mut text = RichText::new(&preview.data_type).monospace();
                            if changed && preview.data_type != column.data_type {
                                text = text.color(Color32::from_rgb(210, 150, 50));
                            }
                            schema_cell(ui, text);
                        });
                        row.col(|ui| {
                            if preview.not_null != column.not_null {
                                paint_cell_background(ui, table_clip, pending_fill(ui));
                            }
                            let mut required = preview.not_null || preview.pk;
                            ui.add_enabled_ui(
                                schema_editable
                                    && !self.safe
                                    && self.pending.is_none()
                                    && !column.pk
                                    && !column.generated
                                    && !dropped,
                                |ui| {
                                    ui.spacing_mut().button_padding = egui::vec2(2.0, 1.0);
                                    ui.spacing_mut().interact_size.y = 20.0;
                                    let widgets = &mut ui.visuals_mut().widgets;
                                    for visuals in [
                                        &mut widgets.inactive,
                                        &mut widgets.hovered,
                                        &mut widgets.active,
                                    ] {
                                        visuals.bg_fill = Color32::TRANSPARENT;
                                        visuals.weak_bg_fill = Color32::TRANSPARENT;
                                        visuals.bg_stroke = egui::Stroke::NONE;
                                    }
                                    egui::ComboBox::from_id_salt(("column-nullable", index))
                                        .selected_text(if required { "NO" } else { "YES" })
                                        .width(ui.available_width())
                                        .icon(|ui, rect, visuals, _| {
                                            paint_arrow(ui, rect, true, visuals.fg_stroke.color)
                                        })
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut required, false, "YES");
                                            ui.selectable_value(&mut required, true, "NO");
                                        });
                                },
                            );
                            if required != (preview.not_null || preview.pk) {
                                set_nullability = Some((index, required));
                            }
                        });
                        row.col(|ui| {
                            let mut text = RichText::new(&preview.default).monospace();
                            if preview.default != column.default {
                                text = text.color(Color32::from_rgb(210, 150, 50));
                            }
                            schema_cell(ui, text);
                        });
                        row.col(|ui| {
                            schema_cell(ui, RichText::new(if column.pk {
                                "PRIMARY KEY"
                            } else if column.generated {
                                "GENERATED"
                            } else {
                                ""
                            }));
                        });
                        let response = row.response();
                        if primary_pressed(&response) {
                            let modifiers = response.ctx.input(|input| input.modifiers);
                            if modifiers.command {
                                if !self.selected_columns.remove(&index) { self.selected_columns.insert(index); }
                                // The anchor always names a selected row, so the inspector follows the set.
                                self.selected_column = if self.selected_columns.contains(&index) { Some(index) } else { self.selected_columns.last().copied() };
                            } else if modifiers.shift {
                                let anchor = *self.selected_column.get_or_insert(index);
                                let position = |i: usize| visible.iter().position(|v| *v == i);
                                // Ranges follow the visible (searched, ranked) row order, not raw column indexes.
                                self.selected_columns = match (position(anchor), position(index)) {
                                    (Some(a), Some(b)) => visible[a.min(b)..=a.max(b)].iter().copied().collect(),
                                    _ => [index].into(),
                                };
                            } else {
                                self.selected_columns = [index].into();
                                self.selected_column = Some(index);
                            }
                        }
                        if !group.is_empty() {
                            response.context_menu(|ui| {
                                let label = if group.len() > 1 { "Revert all changes to this column" } else { "Revert change" };
                                if ui.button(label).clicked() { revert = Some(group); ui.close(); }
                            });
                        }
                    });
                });
        });
        if let Some(group) = revert {
            // Highest first so earlier positions stay valid.
            for position in group.iter().rev() { self.changes.remove(*position); }
            self.record_changes();
            self.review = None;
        }
        if cancel_rename {
            self.rename = None;
            self.rename_inline = false;
        } else if finish_rename && !self.finish_inline_rename() {
            return;
        }
        if let Some((index, required)) = set_nullability
            && self.finish_inline_rename()
        {
            self.stage_column_nullability(index, required);
        }
        if let Some(draft) = start_rename
            && self.finish_inline_rename()
        {
            self.rename = Some(draft);
            self.rename_inline = true;
            self.rename_focus = true;
        }
    }

    fn stage_column_nullability(&mut self, index: usize, required: bool) {
        if self.safe || self.pending.is_some() || !self.supports_schema_changes() {
            return;
        }
        let Some(column) = self.columns.get(index) else {
            return;
        };
        if column.pk || column.generated || self.column_drop_staged(&column.name) {
            return;
        }
        let name = column.name.clone();
        let not_null = (required != column.not_null).then_some(required);
        let mut data_type = None;
        let mut default = None;
        self.changes.retain(|change| {
            if let Change::AlterColumn {
                table,
                column,
                data_type: old_type,
                default: old_default,
                ..
            } = change
                && table == &self.browse.table
                && column == &name
            {
                data_type = old_type.clone();
                default = old_default.clone();
                false
            } else {
                true
            }
        });
        if data_type.is_some() || not_null.is_some() || default.is_some() {
            self.changes.push(Change::AlterColumn {
                table: self.browse.table.clone(),
                column: name,
                data_type,
                not_null,
                default,
            });
        }
        self.record_changes();
    }

    fn finish_inline_rename(&mut self) -> bool {
        if !self.rename_inline {
            return true;
        }
        let Some((from, to)) = self.rename.as_ref() else {
            self.rename_inline = false;
            return true;
        };
        if to.trim().is_empty() || to.contains('\0') {
            self.error = Some("Column name cannot be empty or contain a null character.".into());
            self.rename_focus = true;
            return false;
        }
        if self.safe || self.pending.is_some() || !self.supports_schema_changes() {
            self.error = Some("Column rename cannot be staged while editing is disabled.".into());
            return false;
        }
        let (from, to) = (from.clone(), to.clone());
        if self.table_change_blocks_edits() {
            self.rename = None;
            self.rename_inline = false;
            return false;
        }
        if self.column_drop_staged(&from) {
            self.error = Some("Revert the drop to edit this column.".into());
            self.rename = None;
            self.rename_inline = false;
            return false;
        }
        self.changes.retain(|c| !matches!(c, Change::RenameColumn {table, from: old, ..} if table == &self.browse.table && old == &from));
        if from != to {
            self.changes.push(Change::RenameColumn {
                table: self.browse.table.clone(),
                from,
                to,
            });
        }
        self.record_changes();
        self.review = None;
        self.rename = None;
        self.rename_inline = false;
        true
    }

    fn finish_cell_edit(&mut self) -> bool {
        if self.navigation_confirmation.is_some() { return false; }
        if let Some(name) = self.edit.as_ref().map(|edit| edit.table.clone()) { self.keep_table_tab(&name); }
        if !self.finish_inline_rename() {
            return false;
        }
        let Some(mut edit) = self.edit.take() else {
            return true;
        };
        if !edit.bulk_rows.is_empty() {
            return self.finish_bulk_edit(edit);
        }
        let value = parse_cell_value(&edit);
        match value {
            Ok(value) => {
                if edit.insert_id.is_some() {
                    self.finish_insert_edit(edit, value);
                    return true;
                }
                let navigation = (edit.advance != 0).then(|| edit.clone());
                let names = (self.view == View::Query).then(|| {
                    self.edit_columns()
                        .iter()
                        .map(|column| column.name.clone())
                        .collect()
                });
                stage_cell_value_with_columns(&mut self.changes, edit, value, names);
                self.record_changes();
                if let Some(source) = navigation {
                    self.edit = next_cell_edit(
                        &source,
                        &self.grid(),
                        self.edit_columns(),
                        &self.changes,
                        &self.field_search,
                    );
                    if let Some(next) = &self.edit {
                        self.selected = self.grid().rows.iter().position(|row| *row == next.row);
                        if next.inspector {
                            self.row_selection.clear();
                        } else if let Some(row) = self.selected {
                            self.row_selection.click(row, false, false, self.selected);
                            self.row_selection.cell_column = self
                                .grid()
                                .columns
                                .iter()
                                .position(|column| *column == next.column)
                                .unwrap_or(0);
                            self.row_selection.pending_cell_scroll = true;
                        }
                    } else if source.advance > 0
                        && !source.inspector
                        && self.view == View::Data && source.table == self.browse.table
                    {
                        self.focus_first_insert();
                    }
                }
                self.review = None;
                true
            }
            Err(error) => {
                self.error = Some(error);
                edit.advance = 0;
                edit.focus = true;
                self.edit = Some(edit);
                false
            }
        }
    }

    fn discard_changes(&mut self) {
        // A running apply owns its plan; never hide changes while it can still commit.
        if self.pending.is_some() {
            return;
        }
        self.edit = None;
        self.changes.clear();
        self.record_changes();
        self.review = None;
        self.rename = None;
        self.add_column = None;
        self.alter_column = None;
        self.index_draft = None;
        self.new_table = None;
        self.table_rename = None;
        self.modify_table = None;
        self.status = "Changes discarded".into();
    }

    fn preview_changes(&mut self) {
        if self.pending.is_some() || self.protection.modal_open() || !self.finish_cell_edit() || self.changes.is_empty() {
            return;
        }
        // Preview is idempotent: pressing its shortcut again must never apply a plan.
        if self.review.is_none() {
            self.dispatch(Command::Plan(self.changes.clone()), Pending::Plan(false));
        }
    }

    fn save_changes(&mut self, _bypass: bool) {
        if self.pending.is_some() || self.protection.modal_open() {
            return;
        }
        if !self.finish_cell_edit() {
            return;
        }
        if self.pending.is_some() || self.changes.is_empty() {
            return;
        }
        if self.safe {
            self.error = Some("Turn off Safe mode before saving changes.".into());
            return;
        }
        if self.review.is_some() {
            self.submit_changes(false);
        } else if self.changes.iter().any(|change| describe_change(change).is_some()) {
            // Structure changes always go through the SQL review and are applied on their own.
            if self.structure_batch_separate() { self.preview_changes(); }
            else { self.error = Some("Save or discard the other staged edits first: structure changes are applied on their own.".into()); }
        } else {
            self.dispatch(Command::Plan(self.changes.clone()), Pending::Plan(true));
        }
    }

    fn submit_changes(&mut self, preview: bool) {
        if let Some(mut plan) = self.review.take() {
            plan.refresh_results = self.tabs.iter().any(|tab| {
                tab.edit_target.as_ref().is_some_and(|target| {
                    self.changes.iter().any(|change| change.table() == target.table)
                })
            });
            if let Some((command, pending)) =
                self.protect_command_with_preview(Command::Apply(plan), Pending::Apply, preview)
            {
                self.dispatch_authorized(command, pending);
            }
        }
    }

    fn windows(&mut self, ctx: &egui::Context) {
        let schema_editable = self.supports_schema_changes();
        if let Some(mut draft) = self.new_table.take() {
            let mut open = true;
            let (mut stage, mut close) = (false, false);
            let sql_name = self.new_table_sql_name(&draft.name);
            let can_stage = self.can_stage_tables() && self.pending.is_none();
            schema_dialog(ctx, "New table", "New table").open(&mut open).show(ctx, |ui| {
                egui::Grid::new("new-table-name").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(f32::INFINITY));
                    ui.end_row();
                });
                ui.add_space(6.0);
                ui.label(RichText::new("Columns").strong());
                let mut remove = None;
                let single = draft.columns.len() == 1;
                egui::ScrollArea::vertical().id_salt("new-table-columns").max_height(200.0).auto_shrink([false, true]).show(ui, |ui| {
                    egui::Grid::new("new-table-columns-grid").num_columns(6).spacing([8.0, 6.0]).show(ui, |ui| {
                        for label in ["Name", "Type", "NOT NULL", "Default", "PK", ""] { ui.label(RichText::new(label).weak()); }
                        ui.end_row();
                        for (i, column) in draft.columns.iter_mut().enumerate() {
                            ui.add(egui::TextEdit::singleline(&mut column.name).desired_width(110.0));
                            ui.add(egui::TextEdit::singleline(&mut column.data_type).desired_width(100.0));
                            let mut required = column.not_null || column.pk;
                            if ui.add_enabled(!column.pk, egui::Checkbox::without_text(&mut required)).on_disabled_hover_text("Primary key columns are always NOT NULL").changed() {
                                column.not_null = required;
                            }
                            ui.add(egui::TextEdit::singleline(&mut column.default).desired_width(90.0))
                                .on_hover_text("Blank: no default. NULL and plain numbers are used as such; anything else is text. Quote text that looks like either: '12', 'NULL'.");
                            ui.add(egui::Checkbox::without_text(&mut column.pk)).on_hover_text("Part of the primary key");
                            if ui.add_enabled(!single, crate::icons::widget("x")).on_hover_text("Remove column").on_disabled_hover_text("A table needs at least one column").clicked() {
                                remove = Some(i);
                            }
                            ui.end_row();
                        }
                    });
                });
                if let Some(i) = remove { draft.columns.remove(i); }
                if draft.columns.len() < 64 && ui.button("+ Column").clicked() {
                    draft.columns.push(NewTableColumn { name: String::new(), data_type: String::new(), not_null: false, default: String::new(), pk: false });
                }
                ui.add_space(6.0);
                ui.label(RichText::new("DDL preview · reviewed again before anything runs").weak());
                let preview = new_table_preview(&self.engine, &sql_name, &draft.columns);
                egui::ScrollArea::both().id_salt("new-table-preview").max_height(120.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(preview).monospace()).wrap_mode(egui::TextWrapMode::Extend).selectable(true));
                });
                if self.safe { ui.colored_label(Color32::from_rgb(220, 100, 90), "Turn off Safe mode to stage table changes."); }
                if let Some(error) = &draft.error { ui.colored_label(Color32::from_rgb(220, 100, 90), error); }
                let (cancel, staged) = schema_dialog_footer(ui, "Stage table", can_stage && !draft.name.trim().is_empty());
                stage = staged;
                close = cancel;
            });
            if close { open = false; }
            if stage {
                match self.stage_new_table(&draft) {
                    Ok(()) => {}
                    Err(error) => { draft.error = Some(error); self.new_table = Some(draft); }
                }
            } else if open {
                self.new_table = Some(draft);
            }
        }
        if let Some(mut draft) = self.table_rename.take() {
            let mut open = true;
            let (mut stage, mut close) = (false, false);
            let can_stage = self.can_stage_tables() && self.pending.is_none();
            schema_dialog(ctx, "Rename table", "Rename table").open(&mut open).show(ctx, |ui| {
                ui.label(RichText::new(format!("Table {}", draft.current)).weak());
                ui.add_space(6.0);
                egui::Grid::new("rename-table-fields").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("New name");
                    ui.add(egui::TextEdit::singleline(&mut draft.to).desired_width(f32::INFINITY));
                    ui.end_row();
                });
                if self.safe { ui.colored_label(Color32::from_rgb(220, 100, 90), "Turn off Safe mode to stage table changes."); }
                if let Some(error) = &draft.error { ui.colored_label(Color32::from_rgb(220, 100, 90), error); }
                let (cancel, staged) = schema_dialog_footer(ui, "Stage rename", can_stage && !draft.to.trim().is_empty() && draft.to.trim() != draft.current);
                stage = staged;
                close = cancel;
            });
            if close { open = false; }
            if stage {
                match self.stage_table_rename(&draft) {
                    Ok(()) => {}
                    Err(error) => { draft.error = Some(error); self.table_rename = Some(draft); }
                }
            } else if open {
                self.table_rename = Some(draft);
            }
        }
        if let Some(modify) = self.modify_table.take() {
            if self.browse.table == modify.table {
                self.modify_table_dialog(ctx, modify);
            } else if self.pending.is_some() {
                // The table is still opening.
                self.modify_table = Some(modify);
            } else {
                self.cancel_modify_table(modify);
            }
        }
        if let Some(mut draft) = self.index_draft.take() {
            let mut open = true;
            let mut stage = false;
            let mut close = false;
            schema_dialog(ctx, if draft.replaces.is_some() { "Edit index" } else { "Create index" }, "Create index")
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(RichText::new(format!("Table {}", draft.table)).weak());
                    ui.add_space(6.0);
                    egui::Grid::new("index-fields").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label("Name");
                        ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(f32::INFINITY));
                        ui.end_row();
                        ui.label("Unique");
                        ui.checkbox(&mut draft.unique, "Reject duplicate key values");
                        ui.end_row();
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new("Index columns, in order").strong());
                    let mut remove = None;
                    let mut movement = None;
                    let key_count = draft.keys.len();
                    for (i, (name, descending)) in draft.keys.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            egui::ComboBox::from_id_salt(("index-key", i))
                                .selected_text(name.as_str())
                                .show_ui(ui, |ui| {
                                    for column in &draft.available_columns {
                                        ui.selectable_value(name, column.clone(), column);
                                    }
                                });
                            ui.checkbox(descending, "Descending")
                                .on_hover_text("Descending order");
                            if ui
                                .add_enabled_ui(i > 0, |ui| {
                                    arrow_button(ui, false, "Move column earlier")
                                })
                                .inner
                                .on_hover_text("Move column earlier")
                                .clicked()
                            {
                                movement = Some((i, i - 1));
                            }
                            if ui
                                .add_enabled_ui(i + 1 < key_count, |ui| {
                                    arrow_button(ui, true, "Move column later")
                                })
                                .inner
                                .on_hover_text("Move column later")
                                .clicked()
                            {
                                movement = Some((i, i + 1));
                            }
                            if ui
                                .add(crate::icons::widget("x"))
                                .on_hover_text("Remove column from index")
                                .clicked()
                            {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        draft.keys.remove(i);
                    }
                    if let Some((a, b)) = movement {
                        draft.keys.swap(a, b);
                    }
                    let next = draft
                        .available_columns
                        .iter()
                        .find(|c| !draft.keys.iter().any(|(key, _)| key == *c))
                        .cloned();
                    if ui
                        .add_enabled(next.is_some(), egui::Button::new("+ Column"))
                        .clicked()
                    {
                        draft.keys.push((next.unwrap(), false));
                    }
                    let (cancel, staged) = schema_dialog_footer(
                        ui,
                        if draft.replaces.is_some() { "Stage index changes" } else { "Stage index" },
                        schema_editable && !self.safe && self.pending.is_none()
                            && !draft.name.trim().is_empty() && !draft.keys.is_empty(),
                    );
                    stage = staged;
                    if cancel { close = true; }
                });
            if close { open = false; }
            if stage && self.table_change_blocks_edits() {
                self.index_draft = Some(draft);
            } else if stage {
                if let Some(old) = &draft.replaces {
                    // One ALTER TABLE drops and re-creates it, so the edit is atomic.
                    self.changes.retain(|c| !matches!(c, Change::DropIndex { table, name } if table == &draft.table && name == old));
                    self.changes.push(Change::DropIndex { table: draft.table.clone(), name: old.clone() });
                }
                self.changes.push(Change::CreateIndex {
                    table: draft.table,
                    name: draft.name,
                    columns: draft.keys,
                    unique: draft.unique,
                });
                self.record_changes();
                self.review = None;
            } else if open {
                self.index_draft = Some(draft);
            }
        }
        if let Some(mut draft) = self.alter_column.take() {
            let mut open = true;
            let mut stage = false;
            let mut close = false;
            schema_dialog(ctx, "Edit column properties", "Edit column properties").open(&mut open).show(ctx,|ui| {
                ui.strong(format!("{}.{}",draft.table,draft.column));
                ui.label(RichText::new(if self.engine == "SQLite" { format!("SQLite will rebuild this table and validate existing rows. Review the migration with {}.", crate::icons::shortcut(ui.ctx(), false, "S")) } else { format!("Review ALTER TABLE statements with {}. Existing rows must satisfy the new type and constraints.", crate::icons::shortcut(ui.ctx(), false, "S")) }).weak());
                ui.add_space(6.0);
                egui::Grid::new("alter-column-fields").num_columns(2).spacing([12.0, 8.0]).show(ui,|ui| {
                    ui.label("Data type"); ui.add(egui::TextEdit::singleline(&mut draft.data_type).desired_width(f32::INFINITY)); ui.end_row();
                    ui.label("Required"); ui.checkbox(&mut draft.not_null,"NOT NULL"); ui.end_row();
                    ui.label("Default");
                    egui::ComboBox::from_id_salt("alter-default-kind").selected_text(["Keep existing","Remove default","NULL","Integer","Real","Text"][draft.default_kind]).show_ui(ui,|ui| {
                        for (i,label) in ["Keep existing","Remove default","NULL","Integer","Real","Text"].iter().enumerate() { ui.selectable_value(&mut draft.default_kind,i,*label); }
                    }); ui.end_row();
                    if draft.default_kind >= 3 { ui.label("Default value"); ui.add(egui::TextEdit::singleline(&mut draft.default_text).desired_width(f32::INFINITY)); ui.end_row(); }
                });
                if let Some(error) = &draft.error { ui.colored_label(Color32::from_rgb(220,100,90),error); }
                let (cancel, staged) = schema_dialog_footer(ui, "Stage column changes", schema_editable && !self.safe && self.pending.is_none());
                stage = staged;
                if cancel { close = true; }
            });
            if close { open = false; }
            if stage && self.table_change_blocks_edits() {
                self.alter_column = Some(draft);
            } else if stage && self.column_drop_staged(&draft.column) {
                draft.error = Some("Revert the drop to edit this column".into());
                self.alter_column = Some(draft);
            } else if stage {
                match draft.change() {
                    Ok(change) => {
                        self.changes.retain(|c|!matches!(c,Change::AlterColumn {table,column,..} if table == &draft.table && column == &draft.column));
                        if !matches!(
                            &change,
                            Change::AlterColumn {
                                data_type: None,
                                not_null: None,
                                default: None,
                                ..
                            }
                        ) {
                            self.changes.push(change);
                        }
                        self.record_changes();
                        self.review = None;
                    }
                    Err(error) => {
                        draft.error = Some(error);
                        self.alter_column = Some(draft);
                    }
                }
            } else if open {
                self.alter_column = Some(draft);
            }
        }
        if let Some(mut draft) = self.add_column.take() {
            let mut open = true;
            let mut stage = false;
            let mut close = false;
            schema_dialog(ctx, "Add column", "Add column")
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(RichText::new(format!("New column in {}", draft.table)).weak());
                    ui.add_space(6.0);
                    egui::Grid::new("new-column-fields")
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("Name");
                            ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(f32::INFINITY));
                            ui.end_row();
                            ui.label("Data type");
                            ui.add(egui::TextEdit::singleline(&mut draft.data_type).desired_width(f32::INFINITY));
                            ui.end_row();
                            ui.label("Required");
                            ui.checkbox(&mut draft.not_null, "NOT NULL");
                            ui.end_row();
                            ui.label("Default");
                            egui::ComboBox::from_id_salt("column-default-kind")
                                .selected_text(
                                    ["No default", "NULL", "Integer", "Real", "Text"]
                                        [draft.default_kind],
                                )
                                .show_ui(ui, |ui| {
                                    for (index, label) in
                                        ["No default", "NULL", "Integer", "Real", "Text"]
                                            .iter()
                                            .enumerate()
                                    {
                                        ui.selectable_value(&mut draft.default_kind, index, *label);
                                    }
                                });
                            ui.end_row();
                            if draft.default_kind >= 2 {
                                ui.label("Default value");
                                ui.add(egui::TextEdit::singleline(&mut draft.default_text).desired_width(f32::INFINITY));
                                ui.end_row();
                            }
                        });
                    if draft.not_null {
                        ui.label("Existing rows require a non-NULL constant default.");
                    }
                    if let Some(error) = &draft.error {
                        ui.colored_label(Color32::from_rgb(220, 100, 90), error);
                    }
                    let (cancel, staged) = schema_dialog_footer(ui, "Stage column", schema_editable && !self.safe && self.pending.is_none());
                    stage = staged;
                    if cancel { close = true; }
                });
            if close { open = false; }
            if stage && self.table_change_blocks_edits() {
                self.add_column = Some(draft);
            } else if stage {
                match draft.definition() {
                    Ok(definition) => {
                        self.changes.push(Change::AddColumn {
                            table: draft.table,
                            definition,
                        });
                        self.record_changes();
                        self.review = None;
                    }
                    Err(error) => {
                        draft.error = Some(error);
                        self.add_column = Some(draft);
                    }
                }
            } else if open {
                self.add_column = Some(draft);
            }
        }
        if !self.rename_inline
            && let Some((from, mut to)) = self.rename.take()
        {
            let mut open = true;
            let mut stage = false;
            let mut close = false;
            schema_dialog(ctx, "Rename column", "Rename column")
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(RichText::new(format!("Rename {}.{}", self.browse.table, from)).weak());
                    ui.add_space(6.0);
                    egui::Grid::new("rename-column-fields").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label("New name");
                        ui.add(egui::TextEdit::singleline(&mut to).desired_width(f32::INFINITY));
                        ui.end_row();
                    });
                    let (cancel, staged) = schema_dialog_footer(ui, "Stage rename",
                        schema_editable && !self.safe && self.pending.is_none() && !to.trim().is_empty() && to != from);
                    stage = staged;
                    if cancel { close = true; }
                });
            if close { open = false; }
            if stage && self.table_change_blocks_edits() {
                // The error is shown; the dialog closes like any refused stage.
            } else if stage && self.column_drop_staged(&from) {
                self.error = Some("Revert the drop to edit this column".into());
            } else if stage {
                self.changes.retain(|c| !matches!(c, Change::RenameColumn { table, from: old, .. } if table == &self.browse.table && old == &from));
                self.changes.push(Change::RenameColumn {
                    table: self.browse.table.clone(),
                    from,
                    to,
                });
                self.record_changes();
                self.review = None;
            } else if open {
                self.rename = Some((from, to));
            }
        }
        let mut history = self.history;
        egui::Window::new("Query history & recovered queries")
            .id(egui::Id::new((
                ctx.viewport_id(),
                "Query history & recovered queries",
            )))
            .open(&mut history)
            .default_width(600.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(450.0)
                    .show(ui, |ui| {
                        for (title, entries) in [
                            ("Recovered unsaved queries", &self.prefs.favorites),
                            ("Recent queries", &self.prefs.history),
                        ] {
                            ui.heading(title);
                            for sql in entries {
                                ui.horizontal(|ui| {
                                    if ui.button("Open").clicked() {
                                        self.tabs[self.tab].sql = sql.clone();
                                        self.tabs[self.tab].refresh_dirty();
                                        self.tabs[self.tab].open = true;
                                        self.tabs[self.tab].focus_editor = true;
                                        self.view = View::Query;
                                    }
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(
                                                sql.lines()
                                                    .filter(|l| !l.trim().starts_with("--"))
                                                    .collect::<Vec<_>>()
                                                    .join(" "),
                                            )
                                            .monospace(),
                                        )
                                        .truncate(),
                                    );
                                });
                            }
                            ui.add_space(16.0);
                        }
                    });
            });
        self.history = history;
        self.connections_window(ctx);
    }
}

impl Rustable {
    pub(crate) fn begin_workspace_frame(&mut self, ctx: &egui::Context) {
        self.settings_shortcut(ctx);
        #[cfg(target_arch = "wasm32")]
        if self.redis_demo_active { return; }
        #[cfg(not(target_arch = "wasm32"))]
        if self.redis_workspace.is_some() { return; }
        let start = Instant::now();
        self.poll_with_notifications(ctx);
        #[cfg(unix)]
        self.matrix_frame(ctx);
        self.workspace_shortcuts(ctx);
        self.toolbar(ctx);
        self.frame_ms = start.elapsed().as_secs_f32() * 1000.0;
    }
    fn workspace_error_toast(&mut self, ctx: &egui::Context) {
        // Query failures already have a persistent home in their results pane.
        let duplicate = self.view == View::Query && self.tabs[self.tab].selected_pin.is_none()
            && self.error.is_some() && self.error == self.tabs[self.tab].result_error;
        if duplicate || self.review.is_some() || self.csv_review.is_some() || self.connections { return; }
        if let Some(error) = self.error.clone() {
            let dismissed = error_toast(ctx, &error, |ui| {
                #[cfg(target_arch = "wasm32")]
                if self.worker.transaction_state() == db::TransactionState::Disconnected
                    && ui.add_enabled(self.changes.is_empty() && self.edit.is_none(), egui::Button::new("Start fresh demo")).clicked() {
                    self.dispatch(Command::Open(None), Pending::Connect(None));
                }
                #[cfg(not(target_arch = "wasm32"))]
                let _ = ui;
            });
            if dismissed { self.error = None; }
        }
    }

    pub(crate) fn render_workspace_frame(&mut self, ctx: &egui::Context) {
        let key = egui::Id::new((ctx.viewport_id(), "table-close-confirmation-open"));
        ctx.data_mut(|data| {
            data.insert_temp(
                key,
                self.close_table_confirmation.is_some() || self.navigation_confirmation.is_some(),
            )
        });
        #[cfg(target_arch = "wasm32")]
        if self.redis_demo_active {
            if self.connections { self.connections_window(ctx); return; }
            if let Some(workspace) = &mut self.redis_workspace {
                workspace.load_preferences(&self.prefs.redis_browser);
                if workspace.show(ctx, "Redis demo · in memory", egui::Color32::from_rgb(140, 50, 45), &mut self.prefs.pane_sizes, &mut self.shared_preferences_dirty) {
                    self.connections = true;
                }
                self.shared_preferences_dirty |= workspace.store_preferences(&mut self.prefs.redis_browser);
            }
            self.settings_window(ctx);
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(workspace) = &mut self.redis_workspace {
            workspace.set_history_profile(self.active_profile.as_ref().map(|profile| profile.id.0));
            workspace.load_preferences(&self.prefs.redis_browser);
            if workspace.show(
                ctx,
                &self.label,
                self.active_profile.as_ref().map_or(
                    egui::Color32::from_rgb(40, 83, 65),
                    |profile| {
                        egui::Color32::from_rgb(
                            profile.color[0],
                            profile.color[1],
                            profile.color[2],
                        )
                    },
                ),
                &mut self.prefs.pane_sizes,
                &mut self.shared_preferences_dirty,
            ) {
                self.manager_requested = true;
            }
            self.shared_preferences_dirty |=
                workspace.store_preferences(&mut self.prefs.redis_browser);
            self.settings_window(ctx);
            return;
        }
        let start = Instant::now();
        if cfg!(feature = "qa") { self.footer(ctx); }
        if ctx.content_rect().width() < 720.0 {
            match self.compact_panel {
                1 => self.sidebar(ctx),
                2 => { let visible = self.inspector; self.inspector = true; self.inspector(ctx); self.inspector = visible; },
                _ => self.workspace(ctx),
            }
        } else {
            if !self.prefs.sidebar_hidden { self.sidebar(ctx); }
            self.inspector(ctx);
            self.workspace(ctx);
        }
        self.windows(ctx);
        self.navigator_window(ctx);
        self.query_monitor_window(ctx);
        self.ddl_window(ctx);
        self.json_window(ctx);
        self.date_window(ctx);
        self.csv_preview_window(ctx);
        self.csv_import_review(ctx);
        self.sidebar_export_window(ctx);
        self.result_share_window(ctx);
        self.settings_window(ctx);
        self.protection_confirmation(ctx);
        self.destructive_confirmation(ctx);
        self.table_close_confirmation(ctx);
        self.navigation_confirmation(ctx);
        #[cfg(target_arch = "wasm32")]
        self.browser_query_save_window(ctx);
        if self.pending.is_some() {
            // The spinner needs animation only while a task is active.
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        }
        self.workspace_error_toast(ctx);
        self.frame_ms += start.elapsed().as_secs_f32() * 1000.0;
    }

}
impl eframe::App for Rustable {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.edit.is_none() { self.paste_requested = false; }
        if self.paste_requested {
            let pasted = ctx.input_mut(|input| {
                let index = input.events.iter().position(|e| matches!(e, egui::Event::Paste(_)))?;
                match input.events.remove(index) { egui::Event::Paste(text) => Some(text), _ => None }
            });
            if let Some(text) = pasted {
                self.paste_requested = false;
                if text.len() > 65536 { self.error = Some("Pasted value exceeds the 64 KiB editor limit.".into()); }
                else if let Some(edit) = &mut self.edit {
                    edit.text = text;
                    if edit.kind == 0 { edit.kind = 3; }
                    edit.bulk_changed = true;
                    edit.focus = true;
                }
            }
        }

        self.begin_workspace_frame(ctx);
        self.render_workspace_frame(ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.save_with_window_documents(storage, Vec::new());
    }
}

#[cfg(feature="qa")]
pub(crate) fn apply_preview_theme(ctx:&egui::Context) {apply_theme(ctx, if std::env::var_os("RUSTABLE_REDIS_LIGHT_CAPTURE").is_some() {Appearance::Light} else {Appearance::Dark});}

fn apply_theme(ctx: &egui::Context, appearance: Appearance) {
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let dark = theme == egui::Theme::Dark;
        let mut visuals = if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        visuals.selection.bg_fill = if dark {
            Color32::from_rgb(24, 91, 186)
        } else {
            Color32::from_rgb(225, 235, 255)
        };
        visuals.selection.stroke = Stroke::new(1.0_f32, BLUE);
        if dark {
            visuals.panel_fill = Color32::from_rgb(29, 29, 29);
            visuals.window_fill = Color32::from_rgb(38, 38, 38);
            visuals.extreme_bg_color = Color32::from_rgb(32, 32, 32);
            visuals.faint_bg_color = Color32::from_rgb(44, 44, 44);
            visuals.override_text_color = Some(Color32::from_rgb(214, 214, 214));
            visuals.hyperlink_color = Color32::from_rgb(127, 177, 255);
            visuals.selection.stroke = Stroke::new(1.0_f32, Color32::from_rgb(220, 233, 255));
            visuals.widgets.noninteractive.bg_stroke =
                Stroke::new(1.0_f32, Color32::from_rgb(57, 57, 57));
        } else {
            visuals.hyperlink_color = BLUE;
            visuals.panel_fill = Color32::from_rgb(248, 250, 253);
            visuals.window_fill = Color32::WHITE;
            visuals.extreme_bg_color = Color32::WHITE;
            visuals.faint_bg_color = Color32::from_rgb(241, 245, 250);
            visuals.override_text_color = Some(Color32::from_rgb(47, 59, 77));
            visuals.widgets.noninteractive.bg_stroke =
                Stroke::new(1.0_f32, Color32::from_rgb(225, 231, 240));
        }
        if appearance.solarized() { crate::solarized::apply(&mut visuals); }
        let mut style = (*ctx.style_of(theme)).clone();
        style.visuals = visuals;
        {
            crate::controls::base_spacing(&mut style.spacing);
            style.animation_time = 0.12;
        }
        ctx.set_style_of(theme, style);
    }
    ctx.set_theme(appearance.preference());
}

fn toolbar_group<R>(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<R> {
    crate::icons::toolbar_group(ui, 3, contents)
}

fn toolbar_action(ui: &mut egui::Ui, kind: u8, selected: bool) -> egui::Response {
    if kind == 2 {
        let (rect, response) = ui.allocate_exact_size(crate::icons::TOOLBAR_BUTTON, egui::Sense::click());
        let visuals = ui.style().interact_selectable(&response, selected);
        if selected || response.hovered() { ui.painter().rect_filled(rect, 12.0, visuals.weak_bg_fill); }
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "SQL", egui::FontId::proportional(12.0), visuals.fg_stroke.color);
        response
    } else {
        crate::icons::button(ui, match kind { 0 => "plug", 1 => "database", 3 => "refresh-cw", 4 => "command", _ => "sliders-horizontal" }, crate::icons::TOOLBAR_BUTTON, selected)
    }
}

fn apply_formatted_sql(tab: &mut QueryTab, formatted: crate::sql_format::Formatted, state: &mut egui::text_edit::TextEditState) {
    if tab.sql != formatted.original { return; }
    if tab.sql == formatted.text {
        tab.cursor = formatted.selection;
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(tab.cursor.start), egui::text::CCursor::new(tab.cursor.end))));
        tab.focus_editor = true;
        return;
    }
    let mut undoer = state.undoer();
    let before = egui::text::CCursorRange::two(egui::text::CCursor::new(tab.cursor.start), egui::text::CCursor::new(tab.cursor.end));
    undoer.add_undo(&(before, tab.sql.clone()));
    tab.sql = formatted.text;
    tab.cursor = formatted.selection;
    let after = egui::text::CCursorRange::two(egui::text::CCursor::new(tab.cursor.start), egui::text::CCursor::new(tab.cursor.end));
    state.cursor.set_char_range(Some(after));
    undoer.add_undo(&(after, tab.sql.clone()));
    state.set_undoer(undoer);
    tab.completion.dismiss();
    tab.refresh_dirty();
    tab.focus_editor = true;
}

fn toggle_line_comments(
    tab: &mut QueryTab,
    dialect: crate::sql::Dialect,
    state: &mut egui::text_edit::TextEditState,
) {
    let cursor = |range: &std::ops::Range<usize>| {
        egui::text::CCursorRange::two(
            egui::text::CCursor::new(range.start),
            egui::text::CCursor::new(range.end),
        )
    };
    let (text, selection) = crate::line_comment::toggle(&tab.sql, tab.cursor.clone(), dialect);
    let mut undoer = state.undoer();
    undoer.add_undo(&(cursor(&tab.cursor), tab.sql.clone()));
    tab.sql = text;
    tab.cursor = selection;
    state.cursor.set_char_range(Some(cursor(&tab.cursor)));
    undoer.add_undo(&(cursor(&tab.cursor), tab.sql.clone()));
    state.set_undoer(undoer);
    tab.completion.dismiss();
    tab.refresh_dirty();
}

fn accept_completion(tab: &mut QueryTab, value: &str, state: &mut egui::text_edit::TextEditState) {
    let mut undoer = state.undoer();
    let before = egui::text::CCursorRange::two(
        egui::text::CCursor::new(tab.cursor.start),
        egui::text::CCursor::new(tab.cursor.end),
    );
    undoer.add_undo(&(before, tab.sql.clone()));
    let caret = tab.completion.apply(&mut tab.sql, value);
    tab.refresh_dirty();
    tab.cursor = caret..caret;
    let after = egui::text::CCursorRange::one(egui::text::CCursor::new(caret));
    state.cursor.set_char_range(Some(after));
    undoer.add_undo(&(after, tab.sql.clone()));
    state.set_undoer(undoer);
}

/// Shared item geometry and selection styling for SQL and Redis sidebars.
pub(crate) fn paint_sidebar_item(ui: &egui::Ui, rect: egui::Rect, label: &str, selected: bool, changed: bool) {
    if selected || changed {
        ui.painter().rect_filled(rect, 4.0, if changed { pending_fill(ui) } else { ui.visuals().selection.bg_fill });
    }
    ui.painter().with_clip_rect(rect).text(
        rect.left_center() + egui::vec2(27.0, 0.0),
        egui::Align2::LEFT_CENTER, label, egui::FontId::monospace(12.0),
        if selected && !changed { ui.visuals().selection.stroke.color } else { ui.visuals().text_color() },
    );
}

/// One child row of the explorer tree; `None` when scrolled out of view (no text shaping).
#[allow(clippy::too_many_arguments)]
fn paint_tree_row(ui: &mut egui::Ui, active: bool, key: &str, indent: f32, label: &str, tag: &str, muted: bool, chevron: Option<bool>) -> Option<egui::Response> {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::hover());
    if !ui.is_rect_visible(rect) { return None; }
    let response = ui.interact(rect, egui::Id::new(("sidebar-row", key)), egui::Sense::click());
    if active { ui.painter().rect_filled(rect, 4.0, ui.visuals().selection.bg_fill); }
    let color = if active { ui.visuals().selection.stroke.color } else if muted { MUTED } else { ui.visuals().text_color() };
    if let Some(open) = chevron {
        let center = rect.left_center() + egui::vec2(indent - 11.0, 0.0);
        let points = if open {
            vec![center + egui::vec2(-3.0, -1.5), center + egui::vec2(3.0, -1.5), center + egui::vec2(0.0, 2.5)]
        } else {
            vec![center + egui::vec2(-1.5, -3.0), center + egui::vec2(-1.5, 3.0), center + egui::vec2(2.5, 0.0)]
        };
        ui.painter().add(egui::Shape::convex_polygon(points, MUTED, egui::Stroke::NONE));
    }
    let tag_width = if tag.is_empty() { 0.0 } else { 44.0 };
    let text_clip = egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x - tag_width, rect.max.y));
    ui.painter().with_clip_rect(text_clip).text(rect.left_center() + egui::vec2(indent, 0.0), egui::Align2::LEFT_CENTER, label, egui::FontId::monospace(12.0), color);
    if !tag.is_empty() {
        ui.painter().text(rect.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, tag, egui::FontId::proportional(10.0), MUTED);
    }
    Some(response)
}

pub(crate) fn sidebar_section_button(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let mut button = egui::Button::new(label).corner_radius(5.0);
    if selected { button = button.fill(ui.visuals().widgets.active.bg_fill); }
    ui.add_sized([ui.available_width().min(64.0), 23.0], button)
}

pub(crate) fn sidebar_search(ui: &mut egui::Ui, text: &mut String, hint: &str) {
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(12.0)
        .inner_margin(egui::Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 18.0;
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), egui::Sense::hover());
                crate::icons::paint(ui.painter(), rect.center(), "search", 14.0, ui.visuals().weak_text_color());
                ui.add_sized([ui.available_width(), 18.0], TextEdit::singleline(text)
                    .frame(false).margin(egui::Margin::ZERO).vertical_align(egui::Align::Center)
                    .font(egui::FontId::proportional(13.0)).hint_text(hint));
            });
        });
}

fn grouped_row_count(value: u64) -> String {
    let digits = value.to_string();
    let mut result = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            result.push(',');
        }
        result.push(digit);
    }
    result
}

fn pagination_label(offset: usize, grid: &Grid) -> String {
    let end = offset.saturating_add(grid.rows.len()) as u64;
    let range = if grid.rows.is_empty() {
        "0".to_owned()
    } else {
        format!(
            "{}–{}",
            grouped_row_count(offset.saturating_add(1) as u64),
            grouped_row_count(end)
        )
    };
    match grid.total_rows {
        Some(total) => format!(
            "{range} of {}{} rows",
            if total.estimated { "~" } else { "" },
            grouped_row_count(total.rows)
        ),
        None if grid.truncated || offset > 0 => format!("{range} of … rows"),
        None => format!("{range} rows"),
    }
}

fn table_status_label(offset: usize, grid: &Grid, selected: usize) -> String {
    if selected == 0 {
        return pagination_label(offset, grid);
    }
    if let Some(total) = grid.total_rows {
        format!(
            "{} of {}{} rows selected",
            grouped_row_count(selected as u64),
            if total.estimated { "~" } else { "" },
            grouped_row_count(total.rows)
        )
    } else {
        format!("{selected} of {} loaded rows selected", grid.rows.len())
    }
}

#[derive(Debug)]
struct TableControlGeometry {
    height: f32,
    left: egui::Rect,
    center: egui::Rect,
    right: egui::Rect,
}

fn table_control_geometry(
    ui: &egui::Ui,
    view: View,
    page_range: &str,
) -> TableControlGeometry {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let measure = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.into(), font.clone(), Color32::WHITE)
            .size()
            .x
    };
    let gap = 6.0;
    let right = if view == View::Data {
        28.0 + 84.0 + measure("Import / Export") + 14.0 + gap * 4.0
    } else {
        measure("Import / Export") + 14.0
    };
    let left = 248.0
        + if view == View::Data {
            28.0 + gap
        } else if view == View::Structure {
            measure("+ Column") + 12.0 + gap
        } else {
            0.0
        };
    let center = if view == View::Data {
        ui.painter()
            .layout_no_wrap(
                page_range.into(),
                egui::FontId::proportional(12.0),
                Color32::WHITE,
            )
            .size()
            .x
            + 8.0
    } else {
        0.0
    };
    let width = (ui.available_width() - 16.0).max(1.0);
    let rect = |x, y, w, h| egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h));
    let fits_one_line = if center == 0.0 {
        left + right + gap <= width
    } else {
        2.0 * left.max(right) + center + gap * 2.0 <= width
    };
    if fits_one_line {
        TableControlGeometry {
            height: 44.0,
            left: rect(0.0, 0.0, left, 28.0),
            center: rect((width - center) * 0.5, 0.0, center, 28.0),
            right: rect(width - right, 0.0, right, 28.0),
        }
    } else if left + center + right + gap * 2.0 <= width {
        // Keep the compact single row when only perfect geometric centering
        // conflicts with the wider action group. Center within the free space.
        let center_x = (left + gap + width - right - gap - center) * 0.5;
        TableControlGeometry {
            height: 44.0,
            left: rect(0.0, 0.0, left, 28.0),
            center: rect(center_x, 0.0, center, 28.0),
            right: rect(width - right, 0.0, right, 28.0),
        }
    } else {
        let left_rows = (left / width).ceil().max(1.0);
        let last_y = left_rows * 34.0;
        let same_line = center + right * 2.0 + gap * 2.0 <= width;
        TableControlGeometry {
            height: 44.0 + last_y + if same_line { 0.0 } else { 34.0 },
            left: rect(0.0, 0.0, width, left_rows * 34.0 - 6.0),
            center: rect(
                (width - center.min(width)) * 0.5,
                last_y,
                center.min(width),
                28.0,
            ),
            right: rect(
                (width - right).max(0.0),
                last_y + if same_line { 0.0 } else { 34.0 },
                right.min(width),
                28.0,
            ),
        }
    }
}

fn query_result_control_geometry(width: f32) -> TableControlGeometry {
    let width = width.max(1.0);
    let rect = |x, y, w| egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, 28.0));
    // Keep the count truly centered; wrap it below the actions on narrow panes.
    if width >= 820.0 {
        TableControlGeometry {
            height: 44.0,
            left: rect(0.0, 0.0, 310.0),
            center: rect((width - 140.0) * 0.5, 0.0, 140.0),
            right: rect(width - 234.0, 0.0, 234.0),
        }
    } else if width >= 550.0 {
        TableControlGeometry {
            height: 78.0,
            left: rect(0.0, 0.0, width - 240.0),
            center: rect(0.0, 34.0, width),
            right: rect(width - 234.0, 0.0, 234.0),
        }
    } else {
        TableControlGeometry { height: 112.0, left: rect(0.0, 0.0, width), center: rect(0.0, 68.0, width), right: rect(0.0, 34.0, width) }
    }
}

fn query_result_view_switch(ui: &mut egui::Ui, current: &mut ResultView) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(210.0, 28.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 6.0, ui.visuals().widgets.inactive.weak_bg_fill);
    for (index, title) in ["Data", "Message", "Chart"].iter().enumerate() {
        let segment = egui::Rect::from_min_size(rect.min + egui::vec2(index as f32 * 70.0, 0.0), egui::vec2(70.0, 28.0));
        if ui.interact(segment, ui.id().with(("query-result-view", index)), egui::Sense::click()).clicked() {
            *current = [ResultView::Data, ResultView::Message, ResultView::Chart][index];
        }
        let selected = *current == [ResultView::Data, ResultView::Message, ResultView::Chart][index];
        if selected {
            ui.painter().rect_filled(segment.shrink(1.0), 5.0, ui.visuals().selection.bg_fill);
        }
        ui.painter().text(segment.center(), egui::Align2::CENTER_CENTER, *title, egui::FontId::proportional(13.0),
            if selected { ui.visuals().selection.stroke.color } else { ui.visuals().text_color() });
    }
}

fn table_view_switch(ui: &mut egui::Ui, current: &mut View) {
    let segments = [
        (View::Data, "Data", 52.0),
        (View::Structure, "Structure", 76.0),
        (View::Indexes, "Index", 54.0),
        (View::Triggers, "Triggers", 66.0),
        (View::Changes, "Changes", 72.0),
    ];
    crate::controls::segments(ui, "table-view", current, &segments);
}


fn filter_button(selected: bool) -> impl egui::Widget {
    move |ui: &mut egui::Ui| {
        let response = ui.add(result_search_button());
        if selected { ui.painter().line_segment([response.rect.left_bottom(), response.rect.right_bottom()], Stroke::new(2.0_f32, ui.visuals().selection.bg_fill)); }
        response.on_hover_text(format!("Show or hide table filters · {}", crate::icons::shortcut(ui.ctx(), false, "F")))
    }
}

fn pagination_button() -> impl egui::Widget {
    move |ui: &mut egui::Ui| { crate::icons::button(ui, "sliders-horizontal", egui::vec2(28.0, 28.0), false) }
}

fn result_pin_button(pinned: bool) -> impl egui::Widget {
    move |ui: &mut egui::Ui| crate::icons::button(ui, "pin", egui::vec2(28.0, 28.0), pinned)
}

fn result_search_button() -> impl egui::Widget {
    move |ui: &mut egui::Ui| crate::icons::button(ui, "search", egui::vec2(28.0, 28.0), false)
}

fn navigation_button(next: bool) -> impl egui::Widget {
    move |ui: &mut egui::Ui| { crate::icons::button(ui, if next { "chevron-right" } else { "chevron-left" }, egui::vec2(28.0, 28.0), false).on_hover_text(if next { "Next page" } else { "Previous page" }) }
}

fn workspace_tab_width(available: f32, count: usize, spacing: f32) -> f32 {
    // Reserve the new-tab control. Overflow only once titles/close controls would
    // otherwise become unusably narrow; the strip remains horizontally scrollable.
    ((available - 24.0 - spacing * count as f32) / count.max(1) as f32).max(72.0)
}

/// Preserve semantic identity when a recycled widget displays a different cell/tab.
/// Timing, position, button and sequence classification belong to shared egui input.
fn same_target_double_click(response: &egui::Response, target: egui::Id) -> bool {
    if !response.clicked() { return false; }
    let key = egui::Id::new((response.ctx.viewport_id(), "last-workspace-click-target"));
    let same_target = response.ctx.data_mut(|data| {
        let previous = data.get_temp::<egui::Id>(key);
        data.insert_temp(key, target);
        previous.is_none_or(|previous| previous == target)
    });
    same_target && response.double_clicked()
}

fn workspace_tab(
    ui: &mut egui::Ui,
    width: f32,
    title: &str,
    selected: bool,
    closable: bool,
    preview: bool,
) -> (egui::Response, bool) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::click());
    paint_workspace_tab(ui, rect, &response, title, selected, preview, 38.0);
    let mut closed = false;
    if closable {
        let close_rect = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 19.0, rect.center().y),
            egui::vec2(20.0, 22.0),
        );
        let close = ui.interact(close_rect, response.id.with("close"), egui::Sense::click());
        crate::icons::paint(ui.painter(), close_rect.center(), "x", 12.0, ui.style().interact(&close).fg_stroke.color);
        closed = close.clicked_by(egui::PointerButton::Middle)
            || close.on_hover_text(format!("Close tab · {} · Reopen {}", crate::icons::shortcut(ui.ctx(), false, "W"), crate::icons::shortcut(ui.ctx(), true, "T"))).clicked();
    }
    (response.on_hover_text(title), closed)
}

fn paint_workspace_tab(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    title: &str,
    selected: bool,
    preview: bool,
    text_inset: f32,
) {
    let dark = ui.visuals().dark_mode;
    let (fill, outline) = match (dark, selected, response.hovered()) {
        (true, true, _) => (78, 96),
        (true, false, true) => (64, 82),
        (true, false, false) => (59, 59),
        (false, true, _) => (255, 190),
        (false, false, true) => (240, 192),
        (false, false, false) => (210, 210),
    };
    let (fill, outline) = if crate::solarized::is_active(ui.visuals()) {
        (if selected || response.hovered() { ui.visuals().panel_fill } else { ui.visuals().faint_bg_color },
         ui.visuals().widgets.noninteractive.bg_stroke.color)
    } else { (Color32::from_gray(fill), Color32::from_gray(outline)) };
    ui.painter().rect(rect, 10.0, fill,
        if selected { Stroke::new(1.0_f32, outline) } else { Stroke::NONE }, egui::StrokeKind::Inside);
    let text_rect = egui::Rect::from_min_max(
        rect.min + egui::vec2(text_inset, 0.0),
        rect.max - egui::vec2(text_inset, 0.0),
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        title.to_owned(),
        egui::FontId::new(12.0, if selected { egui::TextStyle::Button.resolve(ui.style()).family } else { egui::FontFamily::Proportional }),
        ui.visuals().text_color(),
    );
    for section in &mut job.sections { section.format.italics = preview; }
    job.wrap.max_width = text_rect.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let pos = text_rect.center() - galley.size() * 0.5;
    ui.painter()
        .with_clip_rect(text_rect.intersect(ui.clip_rect()))
        .galley(pos, galley, ui.visuals().text_color());
}

fn field_value_menu(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(16.0, 22.0), egui::Sense::click());
    let visuals = ui.style().interact(&response);
    crate::icons::paint(
        ui.painter(),
        rect.center(),
        "chevron-down",
        14.0,
        visuals.fg_stroke.color,
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            "Field value actions",
        )
    });
    egui::Popup::menu(&response).show(contents);
    response
}

// Keep metadata fields compact regardless of viewport height or value length.
fn compact_property(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(RichText::new(label).small().color(MUTED));
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(4, 2))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.allocate_ui_with_layout(
                egui::vec2(width, 22.0),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    if clipboard_button(ui).clicked() {
                        ui.ctx().copy_text(value.to_owned());
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(value).monospace()).truncate())
                            .on_hover_text(value);
                    });
                },
            );
        });
    ui.add_space(3.0);
}

// Query the press event, not persistent button-down state: command-click toggles
// once, and releasing or dragging a held button never applies selection again.
fn primary_pressed(response: &egui::Response) -> bool {
    response.enabled()
        && response.contains_pointer()
        && response
            .ctx
            .input(|input| input.pointer.button_pressed(egui::PointerButton::Primary))
}

// Bounded, softly shaded ribbons: activity, never a completion percentage.
fn paint_connection_activity(painter: &egui::Painter, rect: egui::Rect, seconds: f32, ink: Color32) {
    let dark = ink.intensity() > 0.6;
    painter.add(egui::Shape::mesh(connection_activity_mesh(rect, seconds, dark)));
}

fn connection_activity_mesh(rect: egui::Rect, seconds: f32, dark: bool) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    if rect.width() < 28.0 || rect.height() < 12.0 || !seconds.is_finite() { return mesh; }
    let segments = ((rect.width() / 12.0).ceil() as usize).clamp(12, 96);
    let height = rect.height().min(rect.width());
    let colors = if dark {
        [Color32::from_rgb(54, 214, 245), Color32::from_rgb(154, 128, 255), Color32::from_rgb(92, 172, 255)]
    } else {
        [Color32::from_rgb(0, 120, 160), Color32::from_rgb(111, 68, 190), Color32::from_rgb(24, 103, 190)]
    };
    for (band, color) in colors.into_iter().enumerate() {
        let start = mesh.vertices.len() as u32;
        for step in 0..=segments {
            let u = step as f32 / segments as f32;
            let phase = u * std::f32::consts::TAU * 1.25 - seconds * 0.85 + band as f32 * 2.1;
            let envelope = (u * std::f32::consts::PI).sin().max(0.0);
            let y = rect.center().y + height * (0.22 * phase.sin() + 0.08 * (phase * 1.7 + seconds * 0.4).cos());
            let x = egui::lerp((rect.left()+13.0)..=(rect.right()-13.0), u);
            // A traveling light crest within each ribbon, not a growing fill.
            let crest = ((u * 9.0 - seconds * 1.4 + band as f32).cos() * 0.5 + 0.5).powi(8);
            let strength = envelope * (0.20 + crest * 0.48);
            let half = height * 0.14;
            for (offset, alpha) in [(-half, 0.0), (0.0, strength), (half, 0.0)] {
                mesh.colored_vertex(egui::pos2(x, y+offset), color.gamma_multiply(alpha));
            }
            if step > 0 {
                let i = start + (step as u32 - 1) * 3;
                for row in 0..2 { mesh.add_triangle(i+row, i+row+3, i+row+1); mesh.add_triangle(i+row+1, i+row+3, i+row+4); }
            }
        }
    }
    mesh
}

pub(crate) fn clipboard_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), "Copy full value")
    });
    let now = ui.input(|i| i.time);
    let feedback_id = response.id.with("copied-until");
    if response.clicked() {
        ui.ctx()
            .data_mut(|data| data.insert_temp(feedback_id, now + 1.1));
    }
    let until = ui
        .ctx()
        .data(|data| data.get_temp::<f64>(feedback_id))
        .unwrap_or(0.0);
    let copied = now < until;
    crate::icons::paint(ui.painter(), rect.center(), if copied { "check" } else { "clipboard" }, 16.0, ui.style().interact(&response).fg_stroke.color);
    if copied { ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(until - now)); }
    response.on_hover_text(if copied { "Copied" } else { "Copy full value" })
}

fn column_preview(column: &Column, table: &str, changes: &[Change]) -> (Column, bool) {
    let mut preview = column.clone();
    let mut changed = false;
    for change in changes {
        match change {
            Change::RenameColumn {
                table: target,
                from,
                to,
            } if target == table && from == &column.name => {
                preview.name = to.clone();
                changed = true;
            }
            Change::AlterColumn {
                table: target,
                column: name,
                data_type,
                not_null,
                default,
            } if target == table && name == &column.name => {
                if let Some(value) = data_type {
                    preview.data_type = value.clone();
                }
                if let Some(value) = not_null {
                    preview.not_null = *value;
                }
                if let Some(value) = default {
                    preview.default = match value {
                        None => String::new(),
                        Some(Value::Text(text)) => format!("'{}'", text.replace('\'', "''")),
                        Some(value) => db::display(value),
                    };
                }
                changed = true;
            }
            _ => {}
        }
    }
    (preview, changed)
}

#[cfg(test)]
mod tests {
    #[test]
    fn staged_schema_preview_combines_changes_without_mutating_loaded_metadata() {
        let column = super::Column {
            name: "value".into(),
            data_type: "TEXT".into(),
            not_null: false,
            default: "'old'".into(),
            pk: false,
            generated: false,
        };
        let changes = vec![
            super::Change::RenameColumn {
                table: "t".into(),
                from: "value".into(),
                to: "renamed".into(),
            },
            super::Change::AlterColumn {
                table: "t".into(),
                column: "value".into(),
                data_type: Some("INTEGER".into()),
                not_null: Some(true),
                default: Some(None),
            },
        ];
        let (preview, changed) = super::column_preview(&column, "t", &changes);
        assert!(changed);
        assert_eq!(preview.name, "renamed");
        assert_eq!(preview.data_type, "INTEGER");
        assert!(preview.not_null);
        assert!(preview.default.is_empty());
        assert_eq!(column.name, "value");
        assert!(!super::column_preview(&column, "other", &changes).1);
    }

    use super::*;

    #[test]
    fn solarized_preferences_restore_and_switch_back_to_standard() {
        let ctx = egui::Context::default();
        for choice in Appearance::ALL {
            let saved = serde_json::to_string(&choice).unwrap();
            let restored: Appearance = serde_json::from_str(&saved).unwrap();
            assert_eq!(restored, choice);
            apply_theme(&ctx, restored);
            let _ = ctx.run(egui::RawInput::default(), |_| {});
            assert_eq!(crate::solarized::is_active(&ctx.style().visuals), choice.solarized());
            if choice.solarized() {
                assert_eq!(ctx.style().visuals.dark_mode, choice == Appearance::SolarizedDark);
            }
        }
        apply_theme(&ctx, Appearance::System);
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            assert!(!crate::solarized::is_active(&ctx.style_of(theme).visuals));
        }
    }

    #[test]
    fn system_theme_tracks_os_and_override_stays_fixed() {
        let ctx = egui::Context::default();
        apply_theme(&ctx, Appearance::System);
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let _ = ctx.run(
                egui::RawInput {
                    system_theme: Some(theme),
                    ..Default::default()
                },
                |_| {},
            );
            assert_eq!(ctx.style().visuals.dark_mode, theme == egui::Theme::Dark);
        }
        ctx.set_theme(Appearance::Dark.preference());
        let _ = ctx.run(
            egui::RawInput {
                system_theme: Some(egui::Theme::Light),
                ..Default::default()
            },
            |_| {},
        );
        assert!(ctx.style().visuals.dark_mode);
        ctx.set_theme(Appearance::System.preference());
        let _ = ctx.run(
            egui::RawInput {
                system_theme: Some(egui::Theme::Light),
                ..Default::default()
            },
            |_| {},
        );
        assert!(!ctx.style().visuals.dark_mode);
    }

    #[test]
    fn editor_tabs_have_distinct_state_ids() {
        let a = QueryTab::new("SELECT 1".into());
        let b = QueryTab::new("SELECT 2".into());
        assert_ne!(a.id, b.id);
        assert_eq!(Appearance::default(), Appearance::System);
    }
}

fn bounded_log_text(text: &str) -> String {
    if text.len() <= 8192 {
        return text.to_owned();
    }
    let mut end = 8192;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… [log truncated]", &text[..end])
}

fn activity_shortcut_modifiers(ctx: &egui::Context) -> egui::Modifiers {
    egui::Modifiers::COMMAND | if ctx.os() == egui::os::OperatingSystem::Mac {
        egui::Modifiers::CTRL
    } else {
        egui::Modifiers::ALT
    }
}

#[cfg(test)]
mod query_notification_tests {
    use super::*;

    #[test]
    fn only_user_query_replies_generate_completion_alerts() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        app.show_query();
        let (sender, receiver) = mpsc::channel();
        app.worker.rx = receiver;
        for (error, expected) in [(None, crate::query_notification::Outcome::Finished),
            (Some("syntax error".to_owned()), crate::query_notification::Outcome::Failed)] {
            app.pending = Some(Pending::Query(0));
            sender.send(Ok(Payload::Query {
                dialect: crate::sql::Dialect::Sqlite,
                report: db::ScriptResult { error, ..Default::default() },
                objects: None, schemas: Default::default(),
            })).unwrap();
            app.poll();
            assert_eq!(app.query_completion.take(), Some(expected));
            app.poll();
            assert_eq!(app.query_completion, None);
        }
        app.pending = Some(Pending::Table);
        sender.send(Err("browse failed".into())).unwrap();
        app.poll();
        assert_eq!(app.query_completion, None);

        app.pending = Some(Pending::Query(0));
        sender.send(Err("connection lost".into())).unwrap();
        app.poll();
        assert_eq!(app.query_completion.take(), Some(crate::query_notification::Outcome::Failed));

        app.pending = Some(Pending::Query(0));
        drop(sender);
        app.poll();
        assert_eq!(app.query_completion.take(), Some(crate::query_notification::Outcome::Failed));
        app.poll();
        assert_eq!(app.query_completion, None);
    }
}

fn activity_description(command: &Command, dialect: crate::sql::Dialect) -> Option<String> {
    match command {
        Command::Query { sql, .. } => Some(bounded_log_text(sql)),
        Command::Apply(plan) => {
            let mut sql = String::from("BEGIN;\n");
            for statement in &plan.statements {
                sql.push_str(&crate::review_sql::readable_dialect(&statement.sql, &statement.parameters, dialect));
                sql.push('\n');
                if sql.len() > 8192 { break; }
            }
            // Logged on dispatch: these are submitted statements, not a claim of success.
            Some(bounded_log_text(&sql))
        }
        _ => None,
    }
}

// Keep empty and short values as easy to activate as a populated input field.
pub(crate) fn compact_inspector_spacing(ui: &mut egui::Ui) {
    ui.spacing_mut().item_spacing = egui::vec2(3.0, 1.0);
    ui.spacing_mut().interact_size.y = 14.0;
}

pub(crate) fn inspector_value_preview(ui: &mut egui::Ui, text: &str, is_null: bool) -> egui::Response {
    let label = if is_null || text.is_empty() {
        RichText::new(if is_null { "NULL" } else { "EMPTY" })
            .monospace()
            .color(ui.visuals().weak_text_color())
    } else {
        RichText::new(text).monospace()
    };
    let size = egui::vec2(ui.available_width(), 22.0);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(size);
            ui.add(
                egui::Label::new(label)
                    .truncate()
                    .halign(egui::Align::Min)
                    .selectable(false),
            );
        },
    )
    .response
    .interact(egui::Sense::click())
}

// Match egui_extras' gapless selection/stripe geometry, including inter-cell spacing.
/// Background only: blank space never acquires row IDs, values or click targets.
/// Keep visible grid scroll handles steady during row selection and keyboard
/// navigation. Restore the caller's style so inspectors/editors retain their own.
pub(crate) fn with_grid_scrollbars(ui: &mut egui::Ui, render: impl FnOnce(&mut egui::Ui)) {
    let previous = ui.spacing().scroll;
    let mut scroll = previous;
    scroll.floating_width = scroll.bar_width;
    scroll.dormant_handle_opacity = 0.7;
    scroll.active_handle_opacity = 0.7;
    scroll.interact_handle_opacity = 0.7;
    scroll.dormant_background_opacity = 0.0;
    scroll.active_background_opacity = 0.0;
    scroll.interact_background_opacity = 0.0;
    ui.spacing_mut().scroll = scroll;
    render(ui);
    ui.spacing_mut().scroll = previous;
}

fn index_cell(ui: &mut egui::Ui, text: RichText) -> egui::Response {
    let rect = ui.max_rect().shrink2(egui::vec2(8.0, 0.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        schema_cell(ui, text)
    }).inner
}

/// Metadata stays on one line; the complete value remains available on hover.
fn schema_cell(ui: &mut egui::Ui, text: RichText) -> egui::Response {
    let full = text.text().to_owned();
    ui.add(egui::Label::new(text).truncate()).on_hover_text(full)
}

pub(crate) fn paint_column_header(ui: &mut egui::Ui, name: &str, direction: Option<bool>) -> egui::Response {
    let rect = ui.max_rect();
    let response = ui.interact(rect, ui.id().with("sort-column"), egui::Sense::click());
    let color = ui.visuals().text_color();
    let galley = ui.painter().layout_no_wrap(
        name.to_owned(),
        egui::TextStyle::Button.resolve(ui.style()),
        color,
    );
    let arrow_width = if direction.is_some() { 16.0 } else { 0.0 };
    let width = galley.size().x + arrow_width;
    ui.allocate_exact_size(egui::vec2(width + 8.0, 20.0), egui::Sense::hover());
    let origin = egui::pos2(
        rect.center().x - width * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter()
        .with_clip_rect(rect)
        .galley(origin, galley.clone(), color);
    if let Some(descending) = direction {
        paint_arrow(
            ui,
            egui::Rect::from_center_size(
                egui::pos2(origin.x + galley.size().x + 10.0, rect.center().y),
                egui::vec2(12.0, 18.0),
            ),
            descending,
            color,
        );
    }
    response
}

fn content_column_widths(ui: &egui::Ui, grid: &Grid) -> Vec<f32> {
    // Bound first-render font measurement; cache until the result allocation changes.
    let sample_rows = (4096 / grid.columns.len().max(1)).clamp(1, 64);
    ui.fonts_mut(|fonts| {
        grid.columns
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let heading = fonts
                    .layout_no_wrap(
                        name.clone(),
                        egui::FontId::proportional(14.0),
                        Color32::WHITE,
                    )
                    .size()
                    .x
                    + 24.0;
                let content = grid
                    .rows
                    .iter()
                    .take(sample_rows)
                    .filter_map(|row| row.get(index))
                    .map(|value| {
                        fonts
                            .layout_no_wrap(
                                db::preview(value, 100).into_owned(),
                                egui::FontId::monospace(12.0),
                                Color32::WHITE,
                            )
                            .size()
                            .x
                            + 10.0
                    })
                    .fold(0.0f32, f32::max);
                heading
                    .max(content)
                    .clamp(
                        crate::column_widths::MIN_WIDTH,
                        crate::column_widths::DEFAULT_WIDTH,
                    )
                    .ceil()
            })
            .collect()
    })
}

pub(crate) fn paint_grid_backdrop(ui: &egui::Ui, widths: &[f32]) {
    let clip = ui.clip_rect();
    let spacing = ui.spacing().item_spacing;
    let origin = ui.cursor().min;
    let gutter_right = (origin.x + widths.first().copied().unwrap_or(0.0) + spacing.x * 0.5)
        .clamp(clip.left(), clip.right());
    ui.painter().rect_filled(
        egui::Rect::from_min_max(clip.min, egui::pos2(gutter_right, clip.bottom())),
        0.0,
        ui.visuals().panel_fill,
    );
    let pitch = 22.0 + spacing.y;
    let first = ((clip.top() - origin.y + spacing.y * 0.5) / pitch)
        .floor()
        .max(0.0) as usize;
    let last = ((clip.bottom() - origin.y + spacing.y * 0.5) / pitch)
        .ceil()
        .max(0.0) as usize;
    for index in first..last {
        if index.is_multiple_of(2) {
            let y = origin.y + index as f32 * pitch - spacing.y * 0.5;
            let rect = egui::Rect::from_min_max(
                egui::pos2(gutter_right, y),
                egui::pos2(clip.right(), y + pitch),
            )
            .intersect(clip);
            ui.painter()
                .rect_filled(rect, 0.0, ui.visuals().faint_bg_color);
        }
    }
    let stroke = egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let mut x = origin.x - spacing.x * 0.5;
    for width in widths {
        x += width + spacing.x;
        if x >= clip.left() && x <= clip.right() {
            ui.painter().line_segment(
                [egui::pos2(x, clip.top()), egui::pos2(x, clip.bottom())],
                stroke,
            );
        }
    }
}

// Rows arrive in selection order (BTreeSet). Separate runs must stay separate:
// enclosing a gap would imply that copying includes unselected rows.
fn grid_selection_rects(ui: &egui::Ui, widths: &[f32], columns: Option<(usize, usize)>, rows: impl Iterator<Item = usize>) -> Vec<egui::Rect> {
    if widths.len() < 2 { return Vec::new(); }
    let last = widths.len() - 2;
    let (first, end) = columns.unwrap_or((0, last));
    if first > end || first > last { return Vec::new(); }
    let spacing = ui.spacing().item_spacing;
    let origin = ui.cursor().min;
    let edge = |column: usize| {
        origin.x - spacing.x * 0.5
            + widths[..column]
                .iter()
                .map(|width| width + spacing.x)
                .sum::<f32>()
    };
    let left = edge(first + 1);
    let right = edge(end.min(last) + 2);
    let pitch = 22.0 + spacing.y;
    let mut rects: Vec<egui::Rect> = Vec::new();
    let mut previous = None;
    for row in rows {
        let top = origin.y + row as f32 * pitch - spacing.y * 0.5;
        if previous.is_some_and(|previous| row == previous + 1) {
            rects.last_mut().unwrap().max.y = top + pitch;
        } else {
            rects.push(egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, top + pitch)));
        }
        previous = Some(row);
    }
    rects
}

fn paint_grid_selected_rows(ui: &egui::Ui, widths: &[f32], rows: impl Iterator<Item = usize>) {
    let clip = ui.clip_rect();
    let spacing = ui.spacing().item_spacing;
    let origin = ui.cursor().min;
    let left = (origin.x + widths.first().copied().unwrap_or(0.0) + spacing.x * 0.5)
        .clamp(clip.left(), clip.right());
    let pitch = 22.0 + spacing.y;
    for index in rows {
        let y = origin.y + index as f32 * pitch - spacing.y * 0.5;
        let rect = egui::Rect::from_min_max(egui::pos2(left, y), egui::pos2(clip.right(), y + pitch)).intersect(clip);
        if rect.is_positive() {
            ui.painter().rect_filled(rect, 0.0, ui.visuals().selection.bg_fill);
        }
    }
}

pub(crate) fn paint_row_number(ui: &mut egui::Ui, number: &str) {
    ui.painter().text(
        ui.max_rect().right_center() - egui::vec2(3.0, 0.0),
        egui::Align2::RIGHT_CENTER,
        number,
        egui::FontId::monospace(11.0),
        MUTED,
    );
}

pub(crate) fn paint_grid_corner(ui: &mut egui::Ui) {
    let center = ui.max_rect().center();
    let stroke = egui::Stroke::new(1.2_f32, MUTED);
    // Small vector expansion mark: independent of installed icon fonts.
    for direction in [
        egui::vec2(-1.0, 0.0),
        egui::vec2(1.0, 0.0),
        egui::vec2(0.0, -1.0),
        egui::vec2(0.0, 1.0),
    ] {
        let tip = center + direction * 7.0;
        let side = egui::vec2(-direction.y, direction.x) * 2.5;
        ui.painter()
            .line_segment([center + direction * 2.5, tip], stroke);
        ui.painter()
            .line_segment([tip - direction * 2.5 + side, tip], stroke);
        ui.painter()
            .line_segment([tip - direction * 2.5 - side, tip], stroke);
    }
}

// TableRow already owns the cell's interaction response. Painting the text
// directly avoids registering a second clickable widget for every visible cell.
#[cfg(test)]
fn paint_grid_text(ui: &mut egui::Ui, text: &str, color: Color32, fit: bool) {
    paint_grid_text_aligned(ui, text, color, fit, false);
}

fn numeric_column_type(data_type: &str) -> bool {
    let base = data_type.split(['(', ' ']).next().unwrap_or("").to_ascii_lowercase();
    matches!(base.as_str(), "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint" | "int2" | "int4" | "int8" | "real" | "float" | "float4" | "float8" | "double" | "decimal" | "numeric" | "number" | "serial" | "bigserial" | "smallserial" | "money")
}

fn paint_grid_text_aligned(ui: &mut egui::Ui, text: &str, color: Color32, fit: bool, numeric: bool) {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(), egui::FontId::monospace(12.0), color,
    );
    job.break_on_newline = true;
    if !fit {
        job.wrap.max_width = ui.available_width();
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
    }
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let right = ui.max_rect().right();
    let (_, rect) = ui.allocate_space(galley.size());
    let pos = if numeric && !fit { egui::pos2((right - galley.size().x - 3.0).max(rect.left()), rect.top()) } else { rect.min };
    ui.painter().galley(pos, galley, color);
}

fn grid_row_fill(ui: &egui::Ui, row: usize) -> Color32 {
    if row.is_multiple_of(2) { ui.visuals().faint_bg_color } else { ui.visuals().panel_fill }
}

fn paint_cell_background(ui: &egui::Ui, table_clip: egui::Rect, fill: Color32) {
    let rect = ui.max_rect().expand2(ui.spacing().item_spacing * 0.5);
    let mut painter = ui.painter().clone();
    painter.set_clip_rect(table_clip);
    painter.rect_filled(rect, 0.0, fill);
}

fn paint_active_cell(ui: &egui::Ui, rect: egui::Rect, table_clip: egui::Rect) {
    let mut painter = ui.painter().clone();
    painter.set_clip_rect(table_clip);
    let coral = Color32::from_rgb(255, 83, 103);
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.5_f32, coral),
        egui::StrokeKind::Inside,
    );
    painter.circle_filled(rect.left_top(), 2.5, coral);
    painter.circle_filled(rect.right_bottom(), 2.5, coral);
}

fn insert_fill(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(29, 73, 52)
    } else {
        Color32::from_rgb(218, 245, 224)
    }
}

fn pending_fill(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(89, 73, 24)
    } else {
        Color32::from_rgb(255, 237, 158)
    }
}

fn cell_edit_id(ui: &egui::Ui, draft: &CellEdit) -> egui::Id {
    if draft.inspector {
        // Virtualized and active-editor scroll layouts have different UI IDs.
        // Keep the input identity stable when focus switches between them.
        egui::Id::new((ui.ctx().viewport_id(), "inspector-cell-edit", &draft.table, &draft.column, draft.insert_id))
    } else {
        ui.make_persistent_id(("cell-edit", &draft.table, &draft.column, draft.inspector, draft.insert_id))
    }
}

// Keep the same draft while focus moves; Escape cancels only this draft.
fn inline_value(ui: &mut egui::Ui, edit: &mut Option<CellEdit>) -> bool {
    let Some(draft) = edit.as_mut() else {
        return false;
    };
    let id = cell_edit_id(ui, draft);
    if !draft.undo_initialized {
        draft.undo_initialized = true;
        // Each cell editing session starts its own typing history.
        let mut state = egui::text_edit::TextEditState::default();
        let cursor = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0), egui::text::CCursor::new(draft.text.chars().count()));
        state.cursor.set_char_range(Some(cursor));
        let mut undoer = state.undoer();
        undoer.add_undo(&(cursor, draft.text.clone()));
        state.set_undoer(undoer);
        state.store(ui.ctx(), id);
    }
    // Capture navigation before TextEdit/egui's focus traversal consumes Tab.
    // Event modifiers, rather than the frame's final modifier state, define direction.
    let advance = if ui.memory(|m| m.has_focus(id)) {
        ui.input_mut(|input| {
            if input.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab) {
                -1
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::Tab) {
                1
            } else {
                0
            }
        })
    } else {
        0
    };
    if draft.focus { ui.memory_mut(|memory| memory.request_focus(id)); }
    let response = ui.add(
        TextEdit::singleline(&mut draft.text)
            .hint_text(RichText::new(if draft.kind == 5 { "DEFAULT" } else if draft.kind == 0 { "NULL" } else { "" }).color(ui.visuals().weak_text_color()))
            .frame(!draft.inspector)
            .cursor_vertical_padding(if draft.inspector { 0.0 } else { 1.5 })
            .margin(if draft.inspector { egui::Margin::ZERO } else { egui::Margin::symmetric(4, 2) })
            .vertical_align(egui::Align::Center)
            .id(id)
            .font(egui::TextStyle::Monospace)
            .background_color(Color32::TRANSPARENT)
            .desired_width(f32::INFINITY),
    );
    if draft.focus || response.gained_focus() {
        let key = egui::Id::new((ui.ctx().viewport_id(), "active-cell-editor"));
        ui.ctx().data_mut(|data| data.insert_temp(key, id));
    }
    draft.bulk_changed |= response.changed();
    if draft.focus {
        response.scroll_to_me(None);
        response.request_focus();
        draft.focus = false;
        return false;
    }
    if (response.has_focus() || response.lost_focus())
        && ui.input(|i| i.key_pressed(egui::Key::Escape))
    {
        *edit = None;
        response.surrender_focus();
        return false;
    }
    if advance != 0 {
        draft.advance = advance;
        response.surrender_focus();
        return true;
    }
    response.lost_focus() && !crate::session_windows::close_confirmation_open(ui.ctx())
}

fn inspector_column_type(column: &Column) -> String {
    let data_type = column.data_type.to_lowercase();
    if column.generated { format!("generated · {data_type}") } else { data_type }
}

fn parse_cell_value(edit: &CellEdit) -> Result<Value, String> {
    if edit.text.len() > 65536 {
        return Err(
            "This value exceeds the 64 KiB inline editor limit. Use SQL for larger values.".into(),
        );
    }
    match edit.kind {
        4 => Ok(edit.original_value.clone()),
        0 if edit.text.is_empty() => Ok(Value::Null),
        1 => edit
            .text
            .parse::<i64>()
            .map(Value::Integer)
            .map_err(|e| e.to_string()),
        2 => edit
            .text
            .parse::<f64>()
            .map_err(|e| e.to_string())
            .and_then(|v| {
                if v.is_finite() {
                    Ok(Value::Real(v))
                } else {
                    Err("Enter a finite number.".into())
                }
            }),
        _ => Ok(Value::Text(edit.text.clone())),
    }
}

#[cfg(test)]
mod inline_edit_tests {
    use super::*;
    fn draft(kind: usize, text: &str) -> CellEdit {
        CellEdit {
            bulk_rows: Vec::new(),
            bulk_changed: false, undo_initialized: false,
            insert_id: None,
            advance: 0,
            table: "customers".into(),
            row: vec![],
            original_value: Value::Null,
            column: "value".into(),
            text: text.into(),
            kind,
            focus: false,
            inspector: false,
        }
    }
    #[test]
    fn typed_inline_values_preserve_null_and_text_distinction() {
        assert_eq!(parse_cell_value(&draft(0, "")), Ok(Value::Null));
        assert_eq!(
            parse_cell_value(&draft(0, "hello")),
            Ok(Value::Text("hello".into()))
        );
        assert_eq!(
            parse_cell_value(&draft(3, "NULL")),
            Ok(Value::Text("NULL".into()))
        );
        assert_eq!(
            parse_cell_value(&draft(3, "")),
            Ok(Value::Text(String::new()))
        );
        assert_eq!(parse_cell_value(&draft(1, "42")), Ok(Value::Integer(42)));
        assert!(parse_cell_value(&draft(1, "42.2")).is_err());
        assert!(parse_cell_value(&draft(2, "NaN")).is_err());
        assert!(parse_cell_value(&draft(2, "inf")).is_err());
    }
}

fn paint_arrow(ui: &egui::Ui, rect: egui::Rect, descending: bool, color: Color32) {
    let center = rect.center();
    let direction = if descending { 1.0 } else { -1.0 };
    let tip = center + egui::vec2(0.0, 4.0 * direction);
    let stroke = Stroke::new(1.4_f32, color);
    ui.painter()
        .line_segment([center - egui::vec2(0.0, 4.0 * direction), tip], stroke);
    ui.painter().add(egui::Shape::line(
        vec![
            tip + egui::vec2(-3.0, -3.0 * direction),
            tip,
            tip + egui::vec2(3.0, -3.0 * direction),
        ],
        stroke,
    ));
}

/// One-line description of a staged structure change; None for row edits.
fn describe_change(change: &Change) -> Option<String> {
    let literal = |value: &Value| match value {
        Value::Null => "NULL".to_owned(),
        Value::Text(text) => format!("'{text}'"),
        value => db::display(value),
    };
    Some(match change {
        Change::CreateIndex { name, columns, unique, .. } => format!(
            "Add {}index {name} on {}",
            if *unique { "unique " } else { "" },
            columns.iter().map(|(column, desc)| if *desc { format!("{column} DESC") } else { column.clone() }).collect::<Vec<_>>().join(", ")
        ),
        Change::DropIndex { name, .. } => format!("Remove index {name}"),
        Change::RenameColumn { from, to, .. } => format!("Rename column {from} → {to}"),
        Change::DropColumn { column, .. } => format!("Remove column {column}"),
        Change::AddColumn { definition, .. } => format!(
            "Add column {} {}{}{}",
            definition.name, definition.data_type,
            if definition.not_null { " NOT NULL" } else { "" },
            definition.default.as_ref().map(|value| format!(" default {}", literal(value))).unwrap_or_default()
        ),
        Change::AlterColumn { column, data_type, not_null, default, .. } => {
            let mut parts = Vec::new();
            if let Some(data_type) = data_type { parts.push(format!("type {data_type}")); }
            if let Some(not_null) = not_null { parts.push(if *not_null { "NOT NULL".into() } else { "nullable".into() }); }
            match default {
                Some(None) => parts.push("no default".into()),
                Some(Some(value)) => parts.push(format!("default {}", literal(value))),
                None => {}
            }
            format!("Change column {column}: {}", parts.join(", "))
        }
        Change::CreateTable { table, columns, .. } => format!(
            "Create table {} ({} column{})", plain_table_name(table), columns.len(), if columns.len() == 1 { "" } else { "s" }),
        Change::RenameTable { table, to } => format!("Rename table {} → {to}", plain_table_name(table)),
        Change::AddForeignKey { name, columns, ref_table, ref_columns, on_delete, on_update, .. } => format!(
            "Add foreign key {name} ({}) → {}({}) ON DELETE {on_delete} ON UPDATE {on_update}",
            columns.join(", "), plain_table_name(ref_table), ref_columns.join(", ")),
        Change::DropForeignKey { name, .. } => format!("Remove foreign key {name}"),
        Change::InsertRow { .. } | Change::DeleteRow { .. } | Change::Cell { .. } => return None,
    })
}

/// The Edit column dialog's draft for a loaded column, starting from any staged edit of it.
fn alter_draft(table: &str, columns: &[Column], changes: &[Change], name: &str) -> Option<AlterDraft> {
    let column = columns.iter().find(|c| c.name == name)?;
    let mut draft = AlterDraft { table:table.to_owned(),column:column.name.clone(),data_type:column.data_type.clone(),original_type:column.data_type.clone(),not_null:column.not_null,original_not_null:column.not_null,default_kind:0,default_text:String::new(),error:None };
    if let Some(Change::AlterColumn { data_type, not_null, default, .. }) = changes.iter().find(|c|matches!(c,Change::AlterColumn {table,column: name,..} if table == &draft.table && name == &draft.column)) {
        if let Some(value) = data_type { draft.data_type = value.clone(); }
        if let Some(value) = not_null { draft.not_null = *value; }
        match default {
            None => {}, Some(None) => draft.default_kind = 1,
            Some(Some(value)) => { draft.default_kind = match value { Value::Null => 2,Value::Integer(_) => 3,Value::Real(_) => 4,_ => 5 }; draft.default_text = db::display(value); }
        }
    }
    Some(draft)
}

/// A catalog table key for display: `"public"."users"` reads as `public.users`.
fn plain_table_name(key: &str) -> String {
    match key.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')).and_then(|inner| inner.split_once("\".\"")) {
        Some((schema, table)) => format!("{}.{}", schema.replace("\"\"", "\""), table.replace("\"\"", "\"")),
        None => key.to_owned(),
    }
}

const SCHEMA_DIALOG_WIDTH: f32 = 560.0;
const MODIFY_DIALOG_WIDTH: f32 = 760.0;

/// Schema editors open centered in the window at a comfortable fixed width.
fn schema_dialog(ctx: &egui::Context, title: &str, id: &str) -> egui::Window<'static> {
    schema_dialog_sized(ctx, title, id, SCHEMA_DIALOG_WIDTH)
}

fn schema_dialog_sized(ctx: &egui::Context, title: &str, id: &str, width: f32) -> egui::Window<'static> {
    egui::Window::new(title.to_owned())
        .id(egui::Id::new((ctx.viewport_id(), id.to_owned())))
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .collapsible(false)
        .resizable(false)
        .min_width(width)
        .max_width(width)
}

/// Right-aligned footer: plain Cancel, then the stage action as the primary button.
/// Returns (cancel, stage).
fn schema_dialog_footer(ui: &mut egui::Ui, label: &str, enabled: bool) -> (bool, bool) {
    ui.add_space(10.0);
    ui.separator();
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), crate::controls::BUTTON_HEIGHT), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let height = crate::controls::BUTTON_HEIGHT;
        let stage = ui.add_enabled(enabled, crate::controls::primary_button(ui, label).min_size(egui::vec2(120.0, height))).clicked();
        let cancel = ui.add(egui::Button::new("Cancel").min_size(egui::vec2(84.0, height))).clicked();
        (cancel, stage)
    }).inner
}

fn arrow_button(ui: &mut egui::Ui, descending: bool, label: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let visuals = ui.style().interact(&response);
    ui.painter().rect_filled(rect, 3.0, visuals.weak_bg_fill);
    paint_arrow(ui, rect, descending, visuals.fg_stroke.color);
    response.on_hover_text(label)
}

#[cfg(test)]
mod interaction_tests {
    include!("connection_activity_benchmark.rs");
    include!("grid_selection_benchmark.rs");
    use super::*;
    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }
    fn edit_frame(
        ctx: &egui::Context,
        edit: &mut Option<CellEdit>,
        events: Vec<egui::Event>,
    ) -> bool {
        let mut finish = false;
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    finish = inline_value(ui, edit);
                });
            },
        );
        finish
    }
    fn draft() -> Option<CellEdit> {
        Some(CellEdit {
            bulk_rows: Vec::new(),
            bulk_changed: false, undo_initialized: false,
            insert_id: None,
            advance: 0,
            table: "customers".into(),
            row: vec![Value::Text("old".into())],
            original_value: Value::Text("old".into()),
            column: "name".into(),
            text: "old".into(),
            kind: 3,
            focus: true,
            inspector: false,
        })
    }
    #[test]
    fn ddl_viewer_owns_shortcuts_and_dismisses_with_escape() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_optional_connection(&ctx, Preferences::default(), None, None);
        app.ddl_preview = Some(("example".into(), "CREATE TABLE example(id INTEGER);".into()));
        assert!(app.dialog_owns_workspace_shortcuts());
        for events in [vec![], vec![egui::Event::Key {
            key: egui::Key::Escape, physical_key: None, pressed: true,
            repeat: false, modifiers: egui::Modifiers::NONE,
        }]] {
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0))),
                events, ..Default::default()
            }, |ctx| app.ddl_window(ctx));
        }
        assert!(app.ddl_preview.is_none());
        assert!(app.pending.is_none());
    }

    #[test]
    fn connection_activity_disappears_and_repainting_settles_when_work_finishes() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_optional_connection(&ctx, Preferences::default(), None, None);
        app.pending = Some(Pending::Query(0));
        for frame in 0..40 {
            if frame == 10 { app.pending = None; }
            let output = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 760.0))),
                time: Some(frame as f64), ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.connection_status(ui));
            });
            let ribbons = output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Mesh(mesh) if mesh.vertices.len() > 100));
            if frame == 9 { assert!(ribbons); }
            if frame == 39 {
                assert!(!ribbons, "finished work must restore the ordinary connection pill");
                assert!(output.viewport_output.values().all(|v| v.repaint_delay > std::time::Duration::from_secs(1)), "idle activity must not request redraws");
            }
        }
    }

    #[test]
    fn connection_activity_is_bounded_animated_and_inside_capsule() {
        for width in [1.0, 28.0, 140.0, 700.0, 4000.0] {
            let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(width, 32.0));
            for dark in [false, true] {
                let first = connection_activity_mesh(rect, 2.0, dark);
                let moved = connection_activity_mesh(rect, 2.5, dark);
                assert!(first.vertices.len() <= 873);
                assert!(first.is_valid());
                if width >= 28.0 { assert_ne!(first.vertices, moved.vertices); }
                for vertex in first.vertices.iter().chain(&moved.vertices) {
                    assert!(rect.contains(vertex.pos));
                    let radius = width.min(32.0)/2.0;
                    let x = vertex.pos.x.clamp(rect.left()+radius, rect.right()-radius);
                    let y = vertex.pos.y.clamp(rect.top()+radius, rect.bottom()-radius);
                    assert!(vertex.pos.distance(egui::pos2(x, y)) <= radius+0.001);
                }
            }
        }
        assert!(connection_activity_mesh(egui::Rect::EVERYTHING, f32::NAN, true).vertices.is_empty());
    }

    #[test]
    fn pagination_reports_ranges_and_distinguishes_estimates() {
        let mut grid = Grid {
            rows: vec![vec![]; 300],
            truncated: true,
            total_rows: Some(db::RowTotal {
                rows: 33_627_412,
                estimated: true,
            }),
            ..Default::default()
        };
        assert_eq!(pagination_label(0, &grid), "1–300 of ~33,627,412 rows");
        grid.total_rows = Some(db::RowTotal {
            rows: 1_200,
            estimated: false,
        });
        assert_eq!(pagination_label(900, &grid), "901–1,200 of 1,200 rows");
        grid.total_rows = None;
        assert_eq!(pagination_label(0, &grid), "1–300 of … rows");
        grid.rows.clear();
        grid.truncated = false;
        grid.total_rows = Some(db::RowTotal {
            rows: 0,
            estimated: false,
        });
        assert_eq!(pagination_label(0, &grid), "0 of 0 rows");
    }

    #[test]
    fn empty_inspector_value_has_full_width_click_target() {
        let ctx = egui::Context::default();
        let mut rect = egui::Rect::NOTHING;
        let mut clicked = false;
        let mut frame = |events| {
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.set_width(300.0);
                        let response = inspector_value_preview(ui, "", false);
                        rect = response.rect;
                        clicked = response.clicked();
                    });
                },
            );
            (rect, clicked)
        };
        let (rect, _) = frame(vec![]);
        assert!(rect.width() >= 300.0);
        assert!(rect.height() >= 22.0);
        let pos = egui::pos2(rect.right() - 5.0, rect.center().y);
        let pointer = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(pos), pointer(true)]);
        assert!(frame(vec![pointer(false)]).1);
    }

    #[test]
    fn entering_cell_edit_selects_value_and_first_frame_typing_replaces_it() {
        for inspector in [false, true] {
            for text in ["old value", "café 東京", "", "42"] {
                let ctx = egui::Context::default();
                let mut edit = draft();
                let value = edit.as_mut().unwrap();
                value.inspector = inspector;
                value.text = text.into();
                edit_frame(&ctx, &mut edit, vec![]);
                let id = ctx.memory(|m| m.focused()).unwrap();
                let range = egui::TextEdit::load_state(&ctx, id).unwrap().cursor.char_range().unwrap().as_sorted_char_range();
                assert_eq!(range, 0..text.chars().count());
                edit_frame(&ctx, &mut edit, vec![egui::Event::Text("replacement".into())]);
                assert_eq!(edit.as_ref().unwrap().text, "replacement");
                // A freshly opened session must not drop text queued before its first frame.
                let mut next = draft();
                next.as_mut().unwrap().inspector = inspector;
                edit_frame(&ctx, &mut next, vec![egui::Event::Text("first".into())]);
                assert_eq!(next.as_ref().unwrap().text, "first");
            }
        }
    }

    #[test]
    fn enter_finishes_inline_draft_and_escape_cancels_without_staging() {
        let ctx = egui::Context::default();
        let mut edit = draft();
        assert!(!edit_frame(&ctx, &mut edit, vec![]));
        assert!(edit_frame(&ctx, &mut edit, vec![key(egui::Key::Enter)]));
        assert!(edit.is_some());
        let ctx = egui::Context::default();
        let mut edit = draft();
        edit_frame(&ctx, &mut edit, vec![]);
        assert!(!edit_frame(&ctx, &mut edit, vec![key(egui::Key::Escape)]));
        assert!(edit.is_none());
    }
    #[test]
    fn shift_tab_finishes_draft_and_requests_previous_cell_from_event_modifiers() {
        let ctx = egui::Context::default();
        let mut edit = draft();
        edit_frame(&ctx, &mut edit, vec![]);
        let event = egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        };
        // Modifier release can share this frame; direction must follow the key event.
        assert!(edit_frame(&ctx, &mut edit, vec![event]));
        assert_eq!(edit.as_ref().unwrap().advance, -1);
        assert_eq!(edit.as_ref().unwrap().text, "old");
    }

    #[test]
    fn segmented_control_hides_separators_beside_the_selected_view() {
        for mut current in [View::Data, View::Structure, View::Indexes, View::Triggers, View::Changes] {
            let ctx = egui::Context::default();
            let output = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| table_view_switch(ui, &mut current));
            });
            let lines = output.shapes.iter().filter(|shape| matches!(&shape.shape,
                egui::Shape::LineSegment { points, .. } if points[0].x == points[1].x && (points[1].y - points[0].y - 16.0).abs() < 0.1)).count();
            assert_eq!(
                lines,
                if matches!(current, View::Data | View::Changes) {
                    3
                } else {
                    2
                }
            );
        }
    }

    #[test]
    fn selection_outline_matches_cell_range_and_separate_full_rows() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let widths = [38.0, 100.0, 160.0, 80.0];
                let spacing = ui.spacing().item_spacing;
                let origin = ui.cursor().min;
                let cells = grid_selection_rects(ui, &widths, Some((1, 2)), [0, 1, 2].into_iter());
                assert_eq!(cells.len(), 1);
                assert_eq!(cells[0].left(), origin.x + 138.0 + spacing.x * 1.5);
                assert_eq!(cells[0].width(), 240.0 + spacing.x * 2.0);
                assert_eq!(cells[0].height(), (22.0 + spacing.y) * 3.0);
                let rows = grid_selection_rects(ui, &widths, None, [0, 2, 3].into_iter());
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0].left(), origin.x + 38.0 + spacing.x * 0.5);
                assert_eq!(rows[0].right(), cells[0].right());
                assert_eq!(rows[0].height(), 22.0 + spacing.y);
                assert_eq!(rows[1].height(), (22.0 + spacing.y) * 2.0);
            });
        });
    }

    #[test]
    fn row_highlight_fills_blank_space_and_clips_scrolled_rows() {
        for offset in [0.0, 80.0] {
            let ctx = egui::Context::default();
            let clip = egui::Rect::from_min_size(egui::pos2(20.0, 30.0), egui::vec2(600.0, 100.0));
            let mut color = Color32::TRANSPARENT;
            let mut left = 0.0;
            let output = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.scope_builder(egui::UiBuilder::new().max_rect(clip.translate(egui::vec2(-offset, -10.0))), |ui| {
                        ui.set_clip_rect(clip);
                        color = ui.visuals().selection.bg_fill;
                        left = (ui.cursor().left() + 40.0 + ui.spacing().item_spacing.x * 0.5).max(clip.left());
                        paint_grid_selected_rows(ui, &[40.0, 100.0], [0, 2, 100].into_iter());
                    });
                });
            });
            let rects: Vec<_> = output.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == color => Some(r.rect), _ => None,
            }).collect();
            assert_eq!(rects.len(), 2);
            for rect in rects {
                assert_eq!(rect.left(), left);
                assert_eq!(rect.right(), clip.right());
                assert!(clip.contains_rect(rect));
            }
        }
    }

    #[test]
    fn blank_grid_stripes_fill_the_viewport_and_columns_follow_horizontal_scroll() {
        for offset in [0.0, 80.0] {
            let ctx = egui::Context::default();
            let clip = egui::Rect::from_min_size(egui::pos2(20.0, 30.0), egui::vec2(600.0, 400.0));
            let mut stripe = Color32::TRANSPARENT;
            let mut expected_line = 0.0;
            let output = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let rect = clip.translate(egui::vec2(-offset, 0.0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                        ui.set_clip_rect(clip);
                        stripe = ui.visuals().faint_bg_color;
                        expected_line = rect.left() + 100.0 + ui.spacing().item_spacing.x * 0.5;
                        paint_grid_backdrop(ui, &[100.0, 100.0]);
                    });
                });
            });
            let stripes: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.fill == stripe => Some(rect.rect),
                    _ => None,
                })
                .collect();
            assert!(stripes.len() > 5 && stripes.len() < 20);
            assert!(
                stripes
                    .iter()
                    .all(|rect| (rect.left() - expected_line).abs() < 0.1
                        && rect.right() == clip.right())
            );
            assert!(stripes.last().unwrap().bottom() > clip.bottom() - 50.0);
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::LineSegment { points, .. } if (points[0].x - expected_line).abs() < 0.1 && points[0].y == clip.top() && points[1].y == clip.bottom())));
        }
    }

    #[test]
    fn grid_gutter_numbers_align_right_and_header_uses_vectors() {
        let ctx = egui::Context::default();
        let mut edge = 0.0;
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.allocate_ui(egui::vec2(38.0, 22.0), |ui| {
                    edge = ui.max_rect().right() - 3.0;
                    paint_row_number(ui, "123");
                    paint_grid_corner(ui);
                });
            });
        });
        let texts: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 1);
        assert_eq!(texts[0].galley.text(), "123");
        assert!((texts[0].pos.x + texts[0].galley.size().x - edge).abs() < 1.0);
        assert_eq!(
            output
                .shapes
                .iter()
                .filter(|shape| matches!(shape.shape, egui::Shape::LineSegment { .. }))
                .count(),
            12
        );
    }

    #[test]
    fn loading_grid_keeps_headers_without_loading_copy_or_stale_cells() {
        let ctx = egui::Context::default();
        let app = Rustable::with_preferences(&ctx, Preferences::default());
        for columns in [vec![], vec!["known_column".to_owned()]] {
            let output = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.empty_data_grid(ui, &columns));
            });
            let text = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ");
            assert!(
                !text.contains("Loading") && !text.contains("appear here") && !text.contains('#')
            );
            if !columns.is_empty() {
                assert!(text.contains("known_column"));
            }
        }
    }

    #[test]
    fn painted_grid_text_preserves_label_layout() {
        for fit in [false, true] {
            for text in ["日本語 with a long value that truncates", "first\nsecond", "", "123.45"] {
                let ctx = egui::Context::default();
                let _ = ctx.run(Default::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut sizes = Vec::new();
                        for direct in [false, true] {
                            let response = ui.allocate_ui(egui::vec2(90.0, 22.0), |ui| {
                                if direct { paint_grid_text(ui, text, Color32::WHITE, fit); }
                                else { ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0).color(Color32::WHITE))
                                    .wrap_mode(if fit { egui::TextWrapMode::Extend } else { egui::TextWrapMode::Truncate })
                                    .selectable(false).sense(egui::Sense::click())); }
                                ui.min_size()
                            });
                            sizes.push(response.inner);
                        }
                        assert!((sizes[0] - sizes[1]).length() < 0.1, "{fit} {text:?}: {sizes:?}");
                    });
                });
            }
        }
    }

    #[test]
    fn painted_cell_retains_context_menu() {
        fn text_pos(shapes: &[egui::epaint::ClippedShape], target: &str) -> Option<egui::Pos2> {
            shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == target => Some(text.pos),
                _ => None,
            })
        }
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.view = View::Data;
        app.table = Arc::new(Grid {
            columns: vec!["value".into()],
            rows: vec![vec![Value::Text("right-click me".into())]],
            ..Default::default()
        });
        let render = |app: &mut Rustable, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 500.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui));
                },
            )
        };
        render(&mut app, vec![]);
        let output = render(&mut app, vec![]);
        let point = text_pos(&output.shapes, "right-click me").unwrap() + egui::vec2(5.0, 5.0);
        render(&mut app, vec![egui::Event::PointerMoved(point), egui::Event::PointerButton {
            pos: point, button: egui::PointerButton::Secondary, pressed: true, modifiers: egui::Modifiers::NONE,
        }]);
        render(&mut app, vec![egui::Event::PointerButton {
            pos: point, button: egui::PointerButton::Secondary, pressed: false, modifiers: egui::Modifiers::NONE,
        }]);
        let output = render(&mut app, vec![]);
        assert!(text_pos(&output.shapes, "Copy cell").is_some());
    }

    #[test]
    fn wide_grid_culling_preserves_keyboard_scroll_and_horizontal_extent() {
        fn has_text(shape: &egui::Shape, needle: &str) -> bool {
            match shape {
                egui::Shape::Text(text) => text.galley.job.text == needle,
                egui::Shape::Vec(shapes) => shapes.iter().any(|s| has_text(s, needle)),
                _ => false,
            }
        }
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.view = View::Data;
        app.table = Arc::new(Grid {
            columns: (0..120).map(|c| format!("column_{c}")).collect(),
            rows: vec![(0..120).map(|c| Value::Text(format!("value_{c}"))).collect()],
            ..Default::default()
        });
        let mut last_visible = false;
        for frame in 0..120 {
            if frame == 3 {
                app.selected = Some(0);
                app.row_selection.rows.insert(0);
                app.row_selection.focused = Some(0);
                app.row_selection.cell_column = 119;
                app.row_selection.pending_cell_scroll = true;
            }
            let output = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 400.0))),
                time: Some(frame as f64 * 0.1),
                ..Default::default()
            }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui)); });
            if frame == 2 {
                assert!(output.shapes.iter().any(|s| has_text(&s.shape, "value_0")));
                assert!(!output.shapes.iter().any(|s| has_text(&s.shape, "value_119")));
            }
            if frame == 119 {
                last_visible = output.shapes.iter().any(|s| has_text(&s.shape, "value_119"));
            }
        }
        assert!(!app.row_selection.pending_cell_scroll);
        assert!(last_visible, "keyboard navigation must reveal the last offscreen column");
    }

    #[test]
    fn smooth_mouse_wheel_moves_wide_grid_in_one_layout_pass() {
        fn text_position(shape: &egui::Shape, needle: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.job.text == needle => Some(text.pos),
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| text_position(s, needle)),
                _ => None,
            }
        }
        for (horizontal, unit, amount, ticks) in [
            (false, egui::MouseWheelUnit::Line, 1.0, 1),
            (false, egui::MouseWheelUnit::Line, 1.0, 4),
            (true, egui::MouseWheelUnit::Line, 1.0, 1),
            (true, egui::MouseWheelUnit::Line, 1.0, 4),
            (false, egui::MouseWheelUnit::Point, 20.0, 1),
            (false, egui::MouseWheelUnit::Point, 20.0, 4),
            (true, egui::MouseWheelUnit::Point, 20.0, 1),
            (true, egui::MouseWheelUnit::Point, 20.0, 4),
        ] {
            let ctx = egui::Context::default();
            crate::scroll_response::install(&ctx);
            let mut app = Rustable::with_preferences(&ctx, Preferences::default());
            app.pending = None;
            app.view = View::Data;
            app.table = Arc::new(Grid {
                columns: (0..120).map(|c| format!("column_{c}")).collect(),
                rows: (0..500)
                    .map(|r| {
                        (0..120)
                            .map(|c| Value::Text(format!("r{r}_c{c}")))
                            .collect()
                    })
                    .collect(),
                ..Default::default()
            });
            let mut positions = Vec::new();
            for frame in 0..65 {
                let mut events = vec![egui::Event::PointerMoved(egui::pos2(400.0,200.0))];
                if (4..4+ticks).contains(&frame) {
                    events.push(egui::Event::MouseWheel { unit, delta:egui::vec2(0.0,-amount), modifiers:if horizontal { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE } });
                }
                let output = ctx.run(egui::RawInput {
                    screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(800.0,400.0))),
                    time:Some(frame as f64 / 120.0), events, ..Default::default()
                }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui)); });
                if frame >= 3 {
                    assert_eq!(output.platform_output.num_completed_passes, 1, "scrolling must not force a second layout pass");
                    positions.push(output.shapes.iter().find_map(|s| text_position(&s.shape, "r8_c2")).expect("reference cell remains visible"));
                }
            }
            let axis = if horizontal { 0 } else { 1 };
            let tick_distance = if unit == egui::MouseWheelUnit::Line { 40.0 } else { 20.0 };
            assert!(positions[0][axis] > positions[1][axis], "scrolling starts in the event frame");
            assert!((positions[0][axis] - positions.last().unwrap()[axis] - tick_distance*ticks as f32).abs() < 1.0);
            assert!((positions[0][1-axis] - positions.last().unwrap()[1-axis]).abs() < 0.01);
            let moving_frames = positions.windows(2).filter(|p| (p[0][axis]-p[1][axis]).abs() > 0.01).count();
            assert!(moving_frames > ticks, "wheel movement should be spread across frames");
            assert_eq!(positions[positions.len()-1], positions[positions.len()-2]);
        }
    }

    #[test]
    #[ignore = "manual wide-grid frame benchmark"]
    fn wide_grid_scroll_frame_benchmark() {
        for (name, unit, horizontal) in [
            ("vertical precise", egui::MouseWheelUnit::Point, false),
            ("horizontal precise", egui::MouseWheelUnit::Point, true),
            ("vertical mouse", egui::MouseWheelUnit::Line, false),
            ("horizontal mouse", egui::MouseWheelUnit::Line, true),
        ] {
            let ctx = egui::Context::default();
            crate::scroll_response::install(&ctx);
            let mut app = Rustable::with_preferences(&ctx, Preferences::default());
            app.pending = None;
            app.view = View::Data;
            app.browse.table = "wide_fixture".into();
            app.table = Arc::new(Grid {
                columns: (0..120).map(|c| format!("column_{c}")).collect(),
                rows: (0..500)
                    .map(|r| {
                        (0..120)
                            .map(|c| Value::Text(format!("member {r} field {c} sample data")))
                            .collect()
                    })
                    .collect(),
                ..Default::default()
            });
            let mut samples = Vec::new();
            let mut event_samples = Vec::new();
            let mut tessellation_samples = Vec::new();
            for frame in 0..180 {
                let mut events = vec![egui::Event::PointerMoved(egui::pos2(600.0,400.0))];
                let has_wheel = unit == egui::MouseWheelUnit::Point || frame % 6 == 0;
                if has_wheel {
                    let amount = if unit == egui::MouseWheelUnit::Point { 20.0 } else { 3.0 } * if frame < 90 { -1.0 } else { 1.0 };
                    events.push(egui::Event::MouseWheel { unit, delta:egui::vec2(0.0, amount), modifiers:if horizontal { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE } });
                }
                let started = std::time::Instant::now();
                let output = ctx.run(egui::RawInput {
                    screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1200.0,800.0))),
                    time:Some(frame as f64 / 120.0), events, ..Default::default()
                }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui)); });
                let layout_ms = started.elapsed().as_secs_f64() * 1000.0;
                let tessellation_start = std::time::Instant::now();
                let _ = ctx.tessellate(output.shapes, output.pixels_per_point);
                let tessellation_ms = tessellation_start.elapsed().as_secs_f64() * 1000.0;
                if frame >= 20 {
                    samples.push(layout_ms);
                    tessellation_samples.push(tessellation_ms);
                    if has_wheel { event_samples.push(layout_ms); }
                }
            }
            samples.sort_by(f64::total_cmp);
            event_samples.sort_by(f64::total_cmp);
            tessellation_samples.sort_by(f64::total_cmp);
            crate::ui_benchmark::report(&format!("grid/{name}/layout"), &samples);
            crate::ui_benchmark::report(&format!("grid/{name}/wheel_layout"), &event_samples);
            crate::ui_benchmark::report(&format!("grid/{name}/tessellation"), &tessellation_samples);
            println!("wide grid {name} CPU frame ms: p50={:.3} p95={:.3}",samples[samples.len()/2],samples[samples.len()*95/100]);
            println!("  wheel-event layout p95={:.3} ms; tessellation p95={:.3} ms", event_samples[event_samples.len()*95/100], tessellation_samples[tessellation_samples.len()*95/100]);
        }
    }

    #[test]
    fn data_grid_restores_profile_geometry_after_restart_and_column_reorder() {
        let scope = crate::column_widths::Scope::Table {
            profile: crate::connection_profiles::ProfileId(42),
            table: "customers".into(),
        };
        let mut prefs = Preferences::default();
        prefs
            .column_widths
            .record(&scope, &["id".into(), "email".into()], &[90.0, 330.0]);
        let serialized = serde_json::to_string(&prefs).unwrap();
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, serde_json::from_str(&serialized).unwrap());
        app.active_profile = Some(ProfileIdentity {
            id: crate::connection_profiles::ProfileId(42),
            name: "Renamed profile".into(),
            environment: "Local".into(),
            color: [0, 0, 0],
        });
        app.pending = None;
        app.view = View::Data;
        app.browse.table = "customers".into();
        app.table = Arc::new(Grid {
            columns: vec!["email".into(), "id".into()],
            ..Default::default()
        });
        for _ in 0..3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 500.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui));
                },
            );
        }
        assert_eq!(
            app.prefs.column_widths.widths(&scope, &app.table.columns),
            vec![330.0, 90.0]
        );
        assert!(
            !app.shared_preferences_dirty,
            "restoring geometry must not publish writes every frame"
        );
        let mut root = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        assert!(
            app.prefs
                .column_widths
                .record(&scope, &app.table.columns, &[360.0, 90.0])
        );
        app.shared_preferences_dirty = true;
        assert!(root.merge_window_preferences(&mut app));
        // A live grid's egui cache must yield to geometry received from another window.
        for _ in 0..2 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 500.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui));
                },
            );
        }
        assert_eq!(
            app.prefs.column_widths.widths(&scope, &app.table.columns),
            vec![360.0, 90.0]
        );
        let mut sibling = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        root.sync_window_preferences(&mut sibling);
        assert_eq!(
            sibling
                .prefs
                .column_widths
                .widths(&scope, &app.table.columns),
            vec![360.0, 90.0]
        );
    }

    #[test]
    fn column_width_drag_persists_after_release_without_resetting() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.active_profile = Some(ProfileIdentity {
            id: crate::connection_profiles::ProfileId(43),
            name: "Resize QA".into(),
            environment: "Local".into(),
            color: [0, 0, 0],
        });
        app.view = View::Data;
        app.browse.table = "customers".into();
        app.table = Arc::new(Grid {
            columns: vec!["id".into(), "email".into()],
            ..Default::default()
        });
        let scope = crate::column_widths::Scope::Table {
            profile: crate::connection_profiles::ProfileId(43),
            table: "customers".into(),
        };
        let mut render = |events: Vec<egui::Event>| {
            ctx.run(
                egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 500.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui));
                },
            )
        };
        render(vec![]);
        let output = render(vec![]);
        let edge = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::LineSegment { points, .. }
                    if (points[0].x - points[1].x).abs() < 0.1
                        && points[0].x > 70.0
                        && points[0].x < 120.0
                        && points[0].y < 25.0
                        && points[1].y > 400.0 =>
                {
                    Some(points[0].x)
                }
                _ => None,
            })
            .expect("first data column resize handle");
        let body_start = egui::pos2(edge, 100.0);
        let body_end = body_start + egui::vec2(80.25, 0.0);
        let hover = render(vec![egui::Event::PointerMoved(body_start)]);
        assert_ne!(hover.platform_output.cursor_icon, egui::CursorIcon::ResizeColumn);
        render(vec![egui::Event::PointerButton { pos: body_start, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }]);
        render(vec![egui::Event::PointerMoved(body_end)]);
        render(vec![egui::Event::PointerButton { pos: body_end, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }]);
        let start = egui::pos2(edge, 18.0);
        // A header-acquired resize must continue if the pointer enters the body.
        let end = start + egui::vec2(80.25, 100.0);
        render(vec![egui::Event::PointerMoved(start)]);
        render(vec![egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        render(vec![egui::Event::PointerMoved(end)]);
        render(vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        for _ in 0..3 {
            render(vec![]);
        }
        let keys = crate::column_widths::Prepared::new(&scope, &app.table.columns);
        assert!(app.prefs.column_widths.has_width(&keys, 0));
        assert!(
            !app.prefs.column_widths.has_width(&keys, 1),
            "unresized column must remain automatic"
        );
        let widths = app.prefs.column_widths.widths(&scope, &app.table.columns);
        assert!(
            (widths[0] - 120.25).abs() < 0.01,
            "resize reverted or was not captured: {widths:?}"
        );
        assert!(
            (widths[1] - 155.0).abs() < 1.0,
            "unrelated column changed: {widths:?}"
        );
        let restarted: Preferences =
            serde_json::from_str(&serde_json::to_string(&app.prefs).unwrap()).unwrap();
        assert_eq!(
            restarted.column_widths.widths(&scope, &app.table.columns),
            widths
        );
    }

    #[test]
    fn grid_scrollbar_style_has_no_hover_or_navigation_fade_and_does_not_leak() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let original = ui.spacing().scroll;
                with_grid_scrollbars(ui, |ui| {
                    let scroll = ui.spacing().scroll;
                    assert!(scroll.dormant_handle_opacity > 0.0);
                    assert_eq!(scroll.dormant_handle_opacity, scroll.active_handle_opacity);
                    assert_eq!(scroll.active_handle_opacity, scroll.interact_handle_opacity);
                    assert_eq!(scroll.floating_width, scroll.bar_width);
                    assert_eq!(
                        scroll.dormant_background_opacity,
                        scroll.active_background_opacity
                    );
                    assert_eq!(
                        scroll.active_background_opacity,
                        scroll.interact_background_opacity
                    );
                });
                assert_eq!(
                    ui.spacing().scroll,
                    original,
                    "grid styling must not affect surrounding UI"
                );
            });
        });
    }

    #[test]
    fn loading_grid_preserves_saved_geometry_during_refresh() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.active_profile = Some(ProfileIdentity {
            id: crate::connection_profiles::ProfileId(46),
            name: "Loading geometry".into(),
            environment: "Local".into(),
            color: [0, 0, 0],
        });
        app.view = View::Data;
        app.browse.table = "customers".into();
        app.table = Arc::new(Grid {
            columns: vec!["id".into(), "email".into()],
            rows: vec![vec![Value::Integer(1), Value::Text("a@example.com".into())]],
            ..Default::default()
        });
        let scope = crate::column_widths::Scope::Table {
            profile: crate::connection_profiles::ProfileId(46),
            table: "customers".into(),
        };
        app.prefs
            .column_widths
            .record(&scope, &app.table.columns, &[80.25, 430.0]);
        let mut positions = Vec::new();
        for loading in [false, false, true] {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 500.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        if loading {
                            app.empty_data_grid(ui, &app.table.columns);
                        } else {
                            app.data_grid(ui);
                        }
                    });
                },
            );
            positions.push(
                output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::LineSegment { points, .. }
                            if (points[0].x - points[1].x).abs() < 0.01
                                && points[0].y > 20.0
                                && points[1].y > 400.0 =>
                        {
                            Some(points[0].x)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
            );
        }
        assert!(!positions[1].is_empty());
        assert_eq!(
            positions[1], positions[2],
            "loading must not reset column boundaries"
        );
    }

    #[test]
    fn column_header_centers_the_text_and_sort_arrow_as_one_group() {
        let ctx = egui::Context::default();
        let mut center = egui::Pos2::ZERO;
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.allocate_ui(egui::vec2(240.0, 25.0), |ui| {
                    center = ui.max_rect().center();
                    paint_column_header(ui, "Name", Some(false));
                });
            });
        });
        let text = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Name" => Some(text),
                _ => None,
            })
            .unwrap();
        assert!((text.pos.x + text.galley.size().x * 0.5 + 8.0 - center.x).abs() < 0.5);
        assert!((text.pos.y + text.galley.size().y * 0.5 - center.y).abs() < 0.5);
    }

    #[test]
    fn content_defaults_keep_ids_compact_without_persisting_automatic_geometry() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.active_profile = Some(ProfileIdentity {
            id: crate::connection_profiles::ProfileId(45),
            name: "Widths".into(),
            environment: "Local".into(),
            color: [0, 0, 0],
        });
        app.view = View::Data;
        app.browse.table = "customers".into();
        app.table = Arc::new(Grid {
            columns: vec!["id".into(), "email".into()],
            rows: vec![vec![
                Value::Integer(1),
                Value::Text("long.email.address@long.example.domain.test".repeat(20)),
            ]],
            ..Default::default()
        });
        let scope = crate::column_widths::Scope::Table {
            profile: crate::connection_profiles::ProfileId(45),
            table: "customers".into(),
        };
        let keys = crate::column_widths::Prepared::new(&scope, &app.table.columns);
        for _ in 0..3 {
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let widths = content_column_widths(ui, &app.table);
                    assert!(widths[0] <= 50.0, "{widths:?}");
                    assert_eq!(
                        widths[1],
                        crate::column_widths::DEFAULT_WIDTH,
                        "long content must not exceed the 155px automatic cap"
                    );
                    let widths_id = ui.make_persistent_id((
                        "restored-grid-widths",
                        Some(&scope),
                        &app.table.columns,
                        app.tab,
                    ));
                    app.data_grid(ui);
                    let rendered = ctx.data(|data| data.get_temp::<Vec<f32>>(widths_id).unwrap());
                    assert_eq!(
                        rendered, widths,
                        "rendered widths must match content defaults"
                    );
                });
            });
        }
        assert!(!app.prefs.column_widths.has_width(&keys, 0));
        assert!(!app.prefs.column_widths.has_width(&keys, 1));
        assert!(!app.shared_preferences_dirty);
        app.prefs
            .column_widths
            .record(&scope, &app.table.columns, &[40.0, 420.0]);
        // Sorting/page refresh replaces the result allocation. Manual widths
        // must still win even when the new content would fit a tiny field.
        app.table = Arc::new(Grid {
            columns: vec!["id".into(), "email".into()],
            rows: vec![vec![Value::Integer(2), Value::Text("x".into())]],
            ..Default::default()
        });
        for _ in 0..2 {
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let id = ui.make_persistent_id((
                        "grid-column-sizing",
                        &app.browse.table,
                        false,
                        app.tab,
                        &app.table.columns,
                    ));
                    app.data_grid(ui);
                    let measured =
                        ctx.data(|data| data.get_temp::<f32>(id.with("widths")).unwrap());
                    assert!(
                        (measured - (38.0 + 40.0 + 420.0 + ui.spacing().item_spacing.x * 3.0))
                            .abs()
                            < 1.0,
                        "manual width lost during refresh: {measured}"
                    );
                });
            });
        }
    }

    #[test]
    fn header_whitespace_sorts_and_selection_keeps_horizontal_extent_stable() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.view = View::Data;
        app.browse.table = "customers".into();
        app.table = Arc::new(Grid {
            columns: vec!["id".into(), "email".into()],
            rows: vec![vec![
                Value::Integer(1),
                Value::Text("customer@example.com".into()),
            ]],
            ..Default::default()
        });
        let fixture = app.table.clone();
        let mut extent = 0.0;
        let mut render = |app: &mut Rustable, events: Vec<egui::Event>| {
            let output = ctx.run(
                egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 500.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let id = ui.make_persistent_id((
                            "grid-column-sizing",
                            &app.browse.table,
                            false,
                            app.tab,
                            &app.table.columns,
                        ));
                        app.data_grid(ui);
                        extent = ctx.data(|data| data.get_temp::<f32>(id.with("widths")).unwrap_or(extent));
                    });
                },
            );
            (output, extent)
        };
        render(&mut app, vec![]);
        let (_, before) = render(&mut app, vec![]);
        let row = egui::pos2(70.0, 45.0);
        render(
            &mut app,
            vec![
                egui::Event::PointerMoved(row),
                egui::Event::PointerButton {
                    pos: row,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let (_, after) = render(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: row,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(app.selected, Some(0));
        assert_eq!(before, after, "selection must not grow horizontal content");
        // Email header has substantial whitespace beyond its short label.
        let header_blank = egui::pos2(200.0, 20.0);
        render(
            &mut app,
            vec![
                egui::Event::PointerMoved(header_blank),
                egui::Event::PointerButton {
                    pos: header_blank,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        render(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: header_blank,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(app.browse.sort, Some(("email".into(), true)));

        // Right-click choices work without cycling through intermediate sorts.
        fn text_center(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                egui::Shape::Vec(shapes) => {
                    shapes.iter().find_map(|shape| text_center(shape, label))
                }
                _ => None,
            }
        }
        for (label, expected) in [
            ("Sort ascending", Some(("email".to_owned(), false))),
            ("Restore default order", None),
        ] {
            app.pending = None;
            app.table = fixture.clone();
            render(&mut app, vec![]);
            app.browse.offset = 500;
            for pressed in [true, false] {
                render(&mut app, vec![egui::Event::PointerMoved(header_blank), egui::Event::PointerButton {
                    pos: header_blank, button: egui::PointerButton::Secondary, pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
            let (output, _) = render(&mut app, vec![]);
            let point = output.shapes.iter().find_map(|shape| text_center(&shape.shape, label)).expect("sort menu item");
            for pressed in [true, false] {
                render(&mut app, vec![egui::Event::PointerMoved(point), egui::Event::PointerButton {
                    pos: point, button: egui::PointerButton::Primary, pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
            assert_eq!(app.browse.sort, expected);
            assert_eq!(app.browse.offset, 0);
        }
    }

    #[test]
    fn fit_columns_measures_untruncated_values_and_keeps_widths_afterward() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.view = View::Data;
        app.table = Arc::new(Grid {
            columns: vec!["id".into(), "email".into()],
            rows: vec![vec![
                Value::Integer(1),
                Value::Text("a.long.customer.address@an.example.company.with.a.longer.organisation.name.test".into()),
            ]],
            ..Default::default()
        });
        let mut widths = Vec::new();
        for frame in 0..7 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 500.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let id = ui.make_persistent_id((
                            "grid-column-sizing",
                            &app.browse.table,
                            false,
                            app.tab,
                            &app.table.columns,
                        ));
                        if frame == 3 {
                            ctx.data_mut(|data| data.insert_temp(id, true));
                        }
                        app.data_grid(ui);
                        widths.push(
                            ctx.data(|data| data.get_temp::<f32>(id.with("widths")).unwrap()),
                        );
                    });
                },
            );
        }
        assert!(widths[6] > widths[2] + 30.0, "{widths:?}");
        assert!((widths[6] - widths[5]).abs() < 1.0, "{widths:?}");
    }

    #[test]
    fn data_row_press_selects_once_and_command_release_does_not_retoggle() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.view = View::Data;
        app.table = Arc::new(Grid {
            columns: (0..120).map(|c| format!("column_{c}")).collect(),
            rows: ["press_first_row", "press_second_row"]
                .into_iter()
                .map(|name| {
                    (0..120)
                        .map(|c| {
                            Value::Text(if c == 0 {
                                name.into()
                            } else {
                                format!("value_{c}")
                            })
                        })
                        .collect()
                })
                .collect(),
            ..Default::default()
        });
        let frame = |app: &mut Rustable, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 500.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui));
                },
            )
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let position = |name| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == name => {
                        Some(text.pos + egui::vec2(3.0, 3.0))
                    }
                    _ => None,
                })
                .unwrap()
        };
        let first = position("press_first_row");
        let second = position("press_second_row");
        let pointer = |pos, pressed, modifiers| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers,
                },
            ]
        };
        frame(&mut app, vec![egui::Event::PointerMoved(first)]);
        assert_eq!(app.selected, None, "hover must not select");
        let pressed_output = frame(&mut app, pointer(first, true, egui::Modifiers::NONE));
        let selected_fill = ctx.style().visuals.selection.bg_fill;
        assert!(pressed_output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Rect(rect) if rect.fill == selected_fill && rect.rect.contains(first))),
            "selection highlight must be painted in the mouse-press frame");
        assert_eq!(pressed_output.platform_output.num_completed_passes, 1);
        assert_eq!(app.selected, Some(0), "text label must select on press");
        frame(&mut app, pointer(first, false, egui::Modifiers::NONE));
        frame(&mut app, pointer(second, true, egui::Modifiers::COMMAND));
        assert_eq!(
            app.row_selection.rows.iter().copied().collect::<Vec<_>>(),
            vec![0, 1]
        );
        frame(&mut app, pointer(second, false, egui::Modifiers::COMMAND));
        assert_eq!(
            app.row_selection.rows.iter().copied().collect::<Vec<_>>(),
            vec![0, 1],
            "release must not toggle again"
        );
        // The gutter selects too, even though its background stays neutral.
        let gutter = egui::pos2(20.0, second.y);
        frame(&mut app, pointer(gutter, true, egui::Modifiers::NONE));
        assert_eq!(app.selected, Some(1));
        frame(&mut app, pointer(gutter, false, egui::Modifiers::NONE));
        assert_eq!(app.selected, Some(1));
        let switched = frame(&mut app, pointer(first, true, egui::Modifiers::NONE));
        let highlighted = |pos| {
            switched.shapes.iter().any(|shape| {
                matches!(&shape.shape,
            egui::Shape::Rect(rect) if rect.fill == selected_fill && rect.rect.contains(pos))
            })
        };
        assert!(
            highlighted(first),
            "new row must be highlighted immediately"
        );
        assert!(
            !highlighted(second),
            "old row highlight must clear in the same frame"
        );
        assert_eq!(switched.platform_output.num_completed_passes, 1);
    }

    #[test]
    fn short_and_empty_results_keep_full_width_striping_without_fake_rows() {
        for count in [0, 2] {
            let ctx = egui::Context::default();
            let mut app = Rustable::with_preferences(&ctx, Preferences::default());
            app.pending = None;
            app.view = View::Data;
            app.selected = None;
            app.table = Arc::new(Grid {
                columns: vec!["id".into()],
                rows: (0..count)
                    .map(|index| vec![Value::Integer(index as i64)])
                    .collect(),
                ..Default::default()
            });
            let mut stripe = Color32::TRANSPARENT;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 500.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        stripe = ui.visuals().faint_bg_color;
                        app.data_grid(ui);
                    });
                },
            );
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == stripe && rect.rect.width() > 700.0 && rect.rect.bottom() > 440.0)));
            assert_eq!(app.table.rows.len(), count);
            assert!(app.selected.is_none());
        }
    }

    include!("cell_edit_contrast_tests.rs");

    #[test]
    fn inline_drafts_stay_neutral_until_staged_and_active_cell_excludes_gutter() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        app.view = View::Data;
        app.browse.table = "customers".into();
        app.table = Arc::new(Grid {
            columns: vec!["name".into()],
            rows: vec![vec![Value::Text("old".into())]],
            ..Default::default()
        });
        app.selected = app.row_selection.click(0, false, false, None);
        app.edit = draft();
        let render = |app: &mut Rustable| {
            let mut pending = Color32::TRANSPARENT;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 500.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        pending = pending_fill(ui);
                        app.data_grid(ui);
                    });
                },
            );
            (output, pending)
        };
        render(&mut app);
        let (untouched, pending) = render(&mut app);
        let has_pending = |output: &egui::FullOutput| {
            output.shapes.iter().any(
                |shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == pending),
            )
        };
        assert!(app.edit.is_some());
        assert!(
            !has_pending(&untouched),
            "entering edit must not imply a staged change"
        );
        app.edit.as_mut().unwrap().text = "new draft".into();
        let (typing, _) = render(&mut app);
        assert!(
            !has_pending(&typing),
            "typing is still a draft until focus leaves/commit"
        );
        assert!(app.changes.is_empty());

        app.edit = None;
        app.changes.push(Change::Cell { original_columns: None,
            table: "customers".into(),
            column: "name".into(),
            original: vec![Value::Text("old".into())],
            value: Value::Text("new draft".into()),
        });
        let (staged, _) = render(&mut app);
        assert!(
            has_pending(&staged),
            "staged changes need the pending-save background"
        );
        let coral = Color32::from_rgb(255, 83, 103);
        let outlines: Vec<_> = staged
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.stroke.color == coral => Some(rect.rect),
                _ => None,
            })
            .collect();
        assert_eq!(outlines.len(), 1, "exactly one active data-cell outline");
        let pending_rect = staged
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == pending => Some(rect.rect),
                _ => None,
            })
            .expect("staged cell background");
        assert_eq!(
            outlines[0], pending_rect,
            "outline must follow the full cell boundaries, not an inset"
        );
        let gutter_right = staged
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "1" => {
                    Some(text.pos.x + text.galley.size().x)
                }
                _ => None,
            })
            .expect("row-number gutter");
        assert!(
            outlines[0].left() > gutter_right,
            "the gutter must not get the cell outline"
        );
        let corners: Vec<_> = staged
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) if circle.fill == coral => Some(circle.center),
                _ => None,
            })
            .collect();
        assert_eq!(
            corners,
            vec![outlines[0].left_top(), outlines[0].right_bottom()]
        );
    }

    #[test]
    fn pending_cell_paint_covers_spacing_and_respects_table_viewport() {
        let ctx = egui::Context::default();
        let mut expected = egui::Rect::NOTHING;
        let mut viewport = egui::Rect::NOTHING;
        let fill = Color32::from_rgb(89, 73, 24);
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                TableBuilder::new(ui)
                    .column(TableColumn::exact(100.0).clip(true))
                    .body(|mut body| {
                        viewport = body.ui_mut().clip_rect();
                        body.row(22.0, |mut row| {
                            row.col(|ui| {
                                expected = ui.max_rect().expand2(ui.spacing().item_spacing * 0.5);
                                paint_cell_background(ui, viewport, fill);
                            });
                        });
                    });
            });
        });
        let painted = output
            .shapes
            .iter()
            .find(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == fill))
            .unwrap();
        let egui::Shape::Rect(rect) = &painted.shape else {
            unreachable!()
        };
        assert_eq!(rect.rect, expected);
        assert_eq!(painted.clip_rect, viewport);
    }

    #[test]
    fn tab_finishes_draft_and_requests_next_cell() {
        let ctx = egui::Context::default();
        let mut edit = draft();
        edit_frame(&ctx, &mut edit, vec![]);
        assert!(edit_frame(&ctx, &mut edit, vec![key(egui::Key::Tab)]));
        assert_eq!(edit.as_ref().unwrap().advance, 1);
    }
    #[test]
    fn clipboard_click_emits_copy_and_schedules_feedback_expiry() {
        let ctx = egui::Context::default();
        let mut rect = egui::Rect::NOTHING;
        let mut id = egui::Id::NULL;
        let mut frame = |time, events| {
            ctx.run(
                egui::RawInput {
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let response = clipboard_button(ui);
                        rect = response.rect;
                        id = response.id;
                        if response.clicked() {
                            ctx.copy_text("full value".into());
                        }
                    });
                },
            )
        };
        frame(1.0, vec![]);
        // Default CentralPanel padding positions the 22px button at (8,8).
        let pos = egui::pos2(19.0, 19.0);
        frame(
            1.1,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let output = frame(
            1.2,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(
            output
                .platform_output
                .commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text == "full value"))
        );
        frame(2.4, vec![]);
        let until = ctx
            .data(|d| d.get_temp::<f64>(id.with("copied-until")))
            .unwrap();
        assert!((until - 2.3).abs() < 0.001);
        assert!(rect.contains(pos));
    }
}

#[cfg(test)]
fn stage_cell_value(changes: &mut Vec<Change>, edit: CellEdit, value: Value) {
    stage_cell_value_with_columns(changes, edit, value, None);
}
fn stage_cell_value_with_columns(changes: &mut Vec<Change>, edit: CellEdit, value: Value, names: Option<Vec<String>>) {
    if changes.iter().any(|change| matches!(change,
        Change::Cell { table, column, original, value: staged, original_columns}
        if original_columns == &names && table == &edit.table && column == &edit.column && original == &edit.row && staged == &value
    )) { return; }
    changes.retain(|change| {
        !matches!(change, Change::Cell { table, column, original, original_columns, .. }
        if original_columns == &names && table == &edit.table && column == &edit.column && original == &edit.row)
    });
    if edit.original_value != value {
        changes.push(Change::Cell { original_columns: names,
            table: edit.table,
            column: edit.column,
            original: edit.row,
            value,
        });
    }
}

#[cfg(test)]
mod staging_tests {
    use super::*;
    fn draft(table: &str) -> CellEdit {
        CellEdit {
            bulk_rows: Vec::new(),
            bulk_changed: false, undo_initialized: false,
            insert_id: None,
            advance: 0,
            table: table.into(),
            row: vec![Value::Integer(1), Value::Text("old".into())],
            original_value: Value::Text("old".into()),
            column: "name".into(),
            text: "new".into(),
            kind: 3,
            focus: false,
            inspector: false,
        }
    }
    #[test]
    fn edits_with_identical_rows_are_isolated_by_source_table() {
        let mut changes = vec![];
        stage_cell_value(
            &mut changes,
            draft("customers"),
            Value::Text("first".into()),
        );
        stage_cell_value(
            &mut changes,
            draft("suppliers"),
            Value::Text("other".into()),
        );
        stage_cell_value(
            &mut changes,
            draft("customers"),
            Value::Text("latest".into()),
        );
        assert_eq!(changes.len(), 2);
        assert!(changes.iter().any(|c| matches!(c, Change::Cell { table, value: Value::Text(value), .. } if table == "suppliers" && value == "other")));
        assert!(changes.iter().any(|c| matches!(c, Change::Cell { table, value: Value::Text(value), .. } if table == "customers" && value == "latest")));
        stage_cell_value(&mut changes, draft("customers"), Value::Text("old".into()));
        assert_eq!(changes.len(), 1);
        assert!(matches!(&changes[0], Change::Cell { table, .. } if table == "suppliers"));
    }
    #[test]
    fn binary_revert_preserves_original_bytes() {
        let mut edit = draft("files");
        edit.original_value = Value::Blob(vec![0, 255, 128]);
        let mut changes = vec![];
        stage_cell_value(&mut changes, edit, Value::Null);
        let mut edit = draft("files");
        edit.original_value = Value::Blob(vec![0, 255, 128]);
        edit.kind = 4;
        let value = parse_cell_value(&edit).unwrap();
        assert_eq!(value, Value::Blob(vec![0, 255, 128]));
        stage_cell_value(&mut changes, edit, value);
        assert!(changes.is_empty());
    }
}

/// "Set Value" helper label for date/time columns.
fn now_label(kind: crate::date_picker::Kind) -> &'static str {
    if kind == crate::date_picker::Kind::Date { "Set today" } else { "Set now" }
}

fn read_only_result_hint(safe: bool, untargeted: bool) -> String {
    if !untargeted && safe {
        "Turn off Safe mode to edit these rows".into()
    } else if untargeted {
        "Read-only result. To edit, select columns from one table including its full primary key (WHERE/ORDER BY/LIMIT allowed)".into()
    } else {
        "Rows cannot be edited while another operation is running".into()
    }
}

fn saved_query_rows(grid: &Grid, table: &str, saved: &[Change], refreshed: &[db::RefreshedRow]) -> Result<Option<Grid>, String> {
    let mut changed = false;
    let mut rows = Vec::with_capacity(grid.rows.len());
    for row in &grid.rows {
        if row_is_deleted(saved, table, row) { changed = true; continue; }
        let edited = saved.iter().any(|change| matches!(change,
            Change::Cell { table: t, original, original_columns, .. } if t == table && original == row && original_columns.as_ref().is_none_or(|names| names == &grid.columns)));
        if edited {
            let refreshed = refreshed
                .iter()
                .find(|saved| {
                    saved.table == table && saved.original == *row && saved.columns == grid.columns
                })
                .ok_or("A saved row could not be located")?;
            if refreshed.values.len() != grid.columns.len() { return Err("Saved row columns changed".into()); }
            rows.push(refreshed.values.clone());
            changed = true;
        } else { rows.push(row.clone()); }
    }
    Ok(changed.then(|| Grid { rows, ..grid.clone() }))
}

fn row_is_deleted(changes: &[Change], table: &str, row: &[Value]) -> bool {
    changes.iter().any(
        |c| matches!(c, Change::DeleteRow { table: t, original } if t == table && original == row),
    )
}
fn toggle_row_deletion(changes: &mut Vec<Change>, table: &str, row: Vec<Value>) {
    if row_is_deleted(changes, table, &row) {
        changes.retain(|c| !matches!(c, Change::DeleteRow { table: t, original } if t == table && original == &row));
    } else {
        changes.push(Change::DeleteRow {
            table: table.into(),
            original: row,
        });
    }
}

#[cfg(test)]
mod deletion_staging_tests {
    use super::*;
    #[test]
    fn restoring_deletion_keeps_previously_staged_cell_edits() {
        let row = vec![Value::Integer(1), Value::Text("old".into())];
        let mut changes = vec![Change::Cell { original_columns: None,
            table: "t".into(),
            column: "name".into(),
            original: row.clone(),
            value: Value::Text("new".into()),
        }];
        toggle_row_deletion(&mut changes, "t", row.clone());
        assert!(row_is_deleted(&changes, "t", &row));
        assert!(!row_is_deleted(&changes, "other", &row));
        toggle_row_deletion(&mut changes, "t", row);
        assert_eq!(changes.len(), 1);
        assert!(matches!(&changes[0],Change::Cell { value:Value::Text(value),.. } if value=="new"));
    }
}

fn saved_row_identity(
    table: &str,
    columns: &[Column],
    row: &[Value],
    changes: &[Change],
) -> Option<Vec<(String, Value)>> {
    if row_is_deleted(changes, table, row) {
        return None;
    }
    let mut keys = Vec::new();
    for (index, column) in columns.iter().enumerate().filter(|(_, c)| c.pk) {
        let mut value = row.get(index)?.clone();
        let mut name = column.name.clone();
        for change in changes {
            match change {
                Change::Cell {
                    table: t,
                    column: c,
                    original,
                    value: v,
                 ..} if t == table && *c == column.name && original == row => value = v.clone(),
                Change::RenameColumn { table: t, from, to }
                    if t == table && *from == column.name =>
                {
                    name = to.clone()
                }
                _ => {}
            }
        }
        keys.push((name, value));
    }
    (!keys.is_empty()).then_some(keys)
}
fn find_saved_row(grid: &Grid, keys: &[(String, Value)]) -> Option<usize> {
    if keys.is_empty() {
        return None;
    }
    grid.rows.iter().position(|row| {
        keys.iter().all(|(name, value)| {
            grid.columns
                .iter()
                .position(|c| c == name)
                .and_then(|i| row.get(i))
                == Some(value)
        })
    })
}

#[cfg(test)]
mod selection_restore_tests {
    use super::*;
    #[test]
    fn restores_by_updated_key_after_reordering_and_key_rename() {
        let column = Column {
            name: "id".into(),
            data_type: "INTEGER".into(),
            not_null: true,
            default: String::new(),
            pk: true,
            generated: false,
        };
        let row = vec![Value::Integer(1)];
        let changes = vec![
            Change::Cell { original_columns: None,
                table: "t".into(),
                column: "id".into(),
                original: row.clone(),
                value: Value::Integer(9),
            },
            Change::RenameColumn {
                table: "t".into(),
                from: "id".into(),
                to: "key".into(),
            },
        ];
        let identity = saved_row_identity("t", &[column], &row, &changes).unwrap();
        let grid = Grid {
            columns: vec!["key".into()],
            rows: vec![vec![Value::Integer(2)], vec![Value::Integer(9)]],
            ..Default::default()
        };
        assert_eq!(find_saved_row(&grid, &identity), Some(1));
        assert_eq!(find_saved_row(&Grid::default(), &identity), None);
        assert!(
            saved_row_identity(
                "t",
                &[],
                &row,
                &[Change::DeleteRow {
                    table: "t".into(),
                    original: row.clone()
                }]
            )
            .is_none()
        );
    }
}

fn next_cell_edit(
    source: &CellEdit,
    grid: &Grid,
    columns: &[Column],
    changes: &[Change],
    field_search: &str,
) -> Option<CellEdit> {
    let width = grid.columns.len();
    if width == 0 || source.advance == 0 {
        return None;
    }
    let row_index = grid.rows.iter().position(|row| *row == source.row)?;
    let column_index = grid
        .columns
        .iter()
        .position(|name| *name == source.column)?;
    cell_edit_from_slot(
        source,
        grid,
        columns,
        changes,
        field_search,
        (row_index * width + column_index) as isize,
    )
}

fn cell_edit_from_slot(
    source: &CellEdit,
    grid: &Grid,
    columns: &[Column],
    changes: &[Change],
    field_search: &str,
    mut slot: isize,
) -> Option<CellEdit> {
    let width = grid.columns.len();
    if width == 0 {
        return None;
    }
    let limit = (grid.rows.len() * width) as isize;
    let visible = crate::search::Query::new(if source.inspector { field_search } else { "" })
        .ranked(grid.columns.iter().enumerate(), |(_, name)| {
            (name.as_str(), "")
        });
    let mut inspector_position = visible
        .iter()
        .position(|(index, _)| *index == slot as usize % width)
        .map_or(
            if source.advance > 0 {
                -1
            } else {
                visible.len() as isize
            },
            |index| index as isize,
        );
    loop {
        if source.inspector {
            inspector_position += isize::from(source.advance.signum());
            if inspector_position < 0 { return None; }
            let column = visible.get(inspector_position as usize)?.0;
            slot = (slot / width as isize) * width as isize + column as isize;
        } else { slot += isize::from(source.advance.signum()); }
        if slot < 0 || slot >= limit {
            return None;
        }
        let row_index = slot as usize / width;
        let column_index = slot as usize % width;
        let row = &grid.rows[row_index];
        let name = &grid.columns[column_index];
        if source.inspector && *row != source.row {
            return None;
        }
        if row_is_deleted(changes, &source.table, row) {
            continue;
        }
        if columns
            .iter()
            .find(|c| c.name == *name)
            .is_none_or(|c| c.generated)
        {
            continue;
        }
        let original = row.get(column_index)?;
        let value = changes
            .iter()
            .find_map(|c| match c {
                Change::Cell {
                    table,
                    column,
                    original: r,
                    value,
                    original_columns,
                } if original_columns
                    .as_ref()
                    .is_none_or(|names| names == &grid.columns)
                    && *table == source.table
                    && column == name
                    && r == row =>
                {
                    Some(value)
                }
                _ => None,
            })
            .unwrap_or(original);
        if matches!(value, Value::Blob(_)) || matches!(value,Value::Text(t) if t.len()>65536) {
            continue;
        }
        return Some(CellEdit {
            bulk_rows: Vec::new(),
            bulk_changed: false, undo_initialized: false,
            insert_id: None,
            advance: 0,
            table: source.table.clone(),
            row: row.clone(),
            original_value: original.clone(),
            column: name.clone(),
            text: if matches!(value, Value::Null) {
                String::new()
            } else {
                db::display(value)
            },
            kind: match value {
                Value::Null => 0,
                Value::Integer(_) => 1,
                Value::Real(_) => 2,
                _ => 3,
            },
            focus: true,
            inspector: source.inspector,
        });
    }
}

#[cfg(test)]
mod cell_navigation_tests {
    use super::*;
    #[test]
    fn navigation_skips_readonly_deleted_and_binary_cells_and_keeps_staged_text() {
        let columns: Vec<_> = ["id", "computed", "blob", "name"]
            .into_iter()
            .map(|name| Column {
                name: name.into(),
                data_type: "TEXT".into(),
                not_null: false,
                default: String::new(),
                pk: name == "id",
                generated: name == "computed",
            })
            .collect();
        let row = |id| {
            vec![
                Value::Integer(id),
                Value::Text("generated".into()),
                Value::Blob(vec![0]),
                Value::Text("original".into()),
            ]
        };
        let grid = Grid {
            columns: columns.iter().map(|c| c.name.clone()).collect(),
            rows: vec![row(1), row(2), row(3)],
            ..Default::default()
        };
        let mut source = CellEdit {
            bulk_rows: Vec::new(),
            bulk_changed: false, undo_initialized: false,
            insert_id: None,
            advance: 1,
            table: "t".into(),
            row: row(1),
            original_value: Value::Integer(1),
            column: "id".into(),
            text: "1".into(),
            kind: 1,
            focus: false,
            inspector: false,
        };
        let changes = vec![
            Change::Cell { original_columns: None,
                table: "t".into(),
                column: "name".into(),
                original: row(1),
                value: Value::Text("staged".into()),
            },
            Change::DeleteRow {
                table: "t".into(),
                original: row(2),
            },
        ];
        let mut next = next_cell_edit(&source, &grid, &columns, &changes, "").unwrap();
        assert_eq!(next.column, "name");
        assert_eq!(next.text, "staged");
        next.advance = 1;
        let mut third = next_cell_edit(&next, &grid, &columns, &changes, "").unwrap();
        assert_eq!(third.row, row(3));
        assert_eq!(third.column, "id");
        third.advance = -1;
        assert_eq!(
            next_cell_edit(&third, &grid, &columns, &changes, "")
                .unwrap()
                .column,
            "name"
        );
        source.advance = -1;
        assert!(next_cell_edit(&source, &grid, &columns, &changes, "").is_none());
        next.inspector = true;
        assert!(next_cell_edit(&next, &grid, &columns, &changes, "").is_none());
        source.advance = 1;
        source.inspector = true;
        assert!(next_cell_edit(&source, &grid, &columns, &changes, "id").is_none());
    }
}

#[cfg(test)]
mod workspace_layout_tests {
    use super::*;

    fn text_positions(shape: &egui::Shape, found: &mut Vec<(String, f32)>) {
        match shape {
            egui::Shape::Text(text) => found.push((text.galley.job.text.clone(), text.pos.y)),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    text_positions(shape, found);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn lazy_details_load_in_workspace_without_inspector_and_do_not_retry_each_frame() {
        for view in [View::Indexes, View::Triggers] {
            let ctx = egui::Context::default();
            let mut app = Rustable::with_optional_connection(&ctx, Preferences::default(), None, None);
            app.browse.table = "details_fixture".into();
            app.table_loaded = true;
            app.details_loaded = false;
            let frame = |app: &mut Rustable| {
                ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))),
                    ..Default::default()
                }, |ctx| app.workspace(ctx))
            };
            app.view = View::Data;
            let _ = frame(&mut app);
            assert!(app.pending.is_none());
            app.view = view;
            let output = frame(&mut app);
            assert!(matches!(app.pending, Some(Pending::Export)));
            let mut text = Vec::new();
            for shape in &output.shapes { text_positions(&shape.shape, &mut text); }
            assert!(text.iter().any(|(text,_)| text == "Loading table details…"));
            // A failed response must offer a retry, never loop requests.
            app.pending = None;
            let output = frame(&mut app);
            assert!(app.pending.is_none());
            text.clear();
            for shape in &output.shapes { text_positions(&shape.shape, &mut text); }
            assert!(text.iter().any(|(text,_)| text == "Retry loading table details"));
        }
    }

    #[test]
    fn beautify_shortcut_is_one_undoable_editor_change() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        let original = "select id,name from customers where id=2;";
        app.tabs[0].sql = original.into();
        app.show_query();
        let frame = |app: &mut Rustable, events| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 920.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.workspace(ctx),
            );
        };
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        frame(&mut app, vec![key(egui::Key::I, egui::Modifiers::COMMAND)]);
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while app.tabs[0].formatter.busy() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
            frame(&mut app, vec![]);
        }
        let formatted = app.tabs[0].sql.clone();
        assert_ne!(formatted, original);
        assert!(formatted.contains('\n'));
        let end = formatted.chars().count();
        assert_eq!(app.tabs[0].cursor, end..end);

        frame(&mut app, vec![key(egui::Key::Z, egui::Modifiers::COMMAND)]);
        assert_eq!(app.tabs[0].sql, original);
        frame(&mut app, vec![key(egui::Key::Z, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT)]);
        assert_eq!(app.tabs[0].sql, formatted);
    }
    #[test]
    fn comment_shortcut_toggles_caret_line_in_session_dialect_and_undoes() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.session_dialect = Some(crate::sql::Dialect::Mysql(Default::default()));
        let original = "SELECT 1;\n# SELECT 2;";
        app.tabs[0].sql = original.into();
        app.show_query();
        let frame = |app: &mut Rustable, events| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 920.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.workspace(ctx),
            );
        };
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        let end = original.chars().count();
        assert_eq!(app.tabs[0].cursor, end..end);
        // MySQL `#` on the caret line counts as a comment, so the first press uncomments.
        frame(&mut app, vec![key(egui::Key::Slash, egui::Modifiers::COMMAND)]);
        assert_eq!(app.tabs[0].sql, "SELECT 1;\nSELECT 2;");
        frame(&mut app, vec![key(egui::Key::Slash, egui::Modifiers::COMMAND)]);
        assert_eq!(app.tabs[0].sql, "SELECT 1;\n-- SELECT 2;");
        frame(&mut app, vec![key(egui::Key::Z, egui::Modifiers::COMMAND)]);
        assert_eq!(app.tabs[0].sql, "SELECT 1;\nSELECT 2;");
        frame(&mut app, vec![key(egui::Key::Z, egui::Modifiers::COMMAND)]);
        assert_eq!(app.tabs[0].sql, original);
    }
    #[test]
    fn completion_tab_accepts_and_undo_redo_preserve_editor_caret() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.tabs[0].sql.clear();
        app.show_query();
        let mut frame = |events| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 920.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.workspace(ctx),
            );
            (app.tabs[0].sql.clone(), app.tabs[0].cursor.clone())
        };
        frame(vec![]);
        frame(vec![]);
        frame(vec![egui::Event::Text("sel".into())]);
        let accepted = frame(vec![egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(accepted, ("SELECT".into(), 6..6));
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let undone = frame(vec![key(egui::Key::Z, egui::Modifiers::COMMAND)]);
        assert_eq!(undone, ("sel".into(), 3..3));
        let redone = frame(vec![key(
            egui::Key::Z,
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        )]);
        assert_eq!(redone, ("SELECT".into(), 6..6));
        let typed = frame(vec![egui::Event::Text(" 42".into())]);
        assert_eq!(typed, ("SELECT 42".into(), 9..9));
    }

    #[test]
    fn clicking_completion_accepts_and_keeps_typing_in_editor() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.tabs[0].sql.clear();
        app.show_query();
        fn suggestion(shape: &egui::Shape) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.job.text == "SELECT" => {
                    Some(text.pos + egui::vec2(4.0, 4.0))
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(suggestion),
                _ => None,
            }
        }
        let mut frame = |events| {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 920.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.workspace(ctx),
            );
            (
                app.tabs[0].sql.clone(),
                output.shapes.iter().find_map(|s| suggestion(&s.shape)),
            )
        };
        frame(vec![]);
        frame(vec![]);
        frame(vec![egui::Event::Text("sel".into())]);
        let (_, point) = frame(vec![]);
        let point = point.expect("visible completion suggestion");
        frame(vec![
            egui::Event::PointerMoved(point),
            egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        let (sql, _) = frame(vec![egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(sql, "SELECT");
        assert_eq!(frame(vec![egui::Event::Text(" 42".into())]).0, "SELECT 42");
    }

    #[test]
    #[ignore = "manual complete workspace selection rendering benchmark"]
    fn wide_workspace_selection_frame_benchmark() {
        for column_count in [12, 120] {
            for inspector in [false, true] {
                let ctx = egui::Context::default();
                crate::scroll_response::install(&ctx);
                let mut app = Rustable::with_preferences(&ctx, Preferences::default());
                app.pending = None;
                app.view = View::Data;
                app.inspector = inspector;
                app.browse.table = "wide_fixture".into();
                app.table = Arc::new(Grid {
                    columns: (0..column_count).map(|c| format!("field_{c}")).collect(),
                    rows: (0..500)
                        .map(|r| {
                            (0..column_count)
                                .map(|c| Value::Text(format!("member {r} field {c} sample data")))
                                .collect()
                        })
                        .collect(),
                    ..Default::default()
                });
                app.columns = app.table.columns.iter().enumerate().map(|(c, name)| Column {
                    name:name.clone(), data_type:"varchar(100)".into(), not_null:false,
                    default:String::new(), pk:c == 0, generated:false,
                }).collect();
                let mut samples = Vec::new();
                for frame in 0..120 {
                    app.selected = Some(frame % 20);
                    let started = std::time::Instant::now();
                    let output = ctx.run(egui::RawInput {
                        screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1440.0,900.0))),
                        time:Some(frame as f64 / 120.0), ..Default::default()
                    }, |ctx| {
                        app.toolbar(ctx);
                        app.sidebar(ctx);
                        app.inspector(ctx);
                        app.workspace(ctx);
                    });
                    let _ = ctx.tessellate(output.shapes, output.pixels_per_point);
                    if frame >= 20 { samples.push(started.elapsed().as_secs_f64()*1000.0); }
                }
                samples.sort_by(f64::total_cmp);
                crate::ui_benchmark::report(&format!("workspace/{column_count}/{inspector}"), &samples);
                println!("workspace selection {column_count} columns inspector={inspector}: CPU layout+tessellation p50={:.3} p95={:.3} ms", samples[samples.len()/2], samples[samples.len()*95/100]);
            }
        }
    }

    fn explorer_app(ctx: &egui::Context) -> Rustable {
        let mut app = Rustable::with_preferences(ctx, Preferences::default());
        app.pending = None;
        let col = |name: &str, pk| db::Column { name: name.into(), data_type: "INTEGER".into(), not_null: false, default: String::new(), pk, generated: false };
        app.objects = vec![Object {
            name: "users".into(), kind: "table".into(), schema: None, display_name: None, metadata_error: None,
            columns: vec![col("id", true), col("age", false)], ddl: String::new(),
        }];
        app
    }
    fn explorer_frame(ctx: &egui::Context, app: &mut Rustable, events: Vec<egui::Event>) -> Vec<String> {
        let time = ctx.input(|input| input.time) + 1.0 / 60.0;
        let output = ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 600.0))),
            time: Some(time), events, ..Default::default()
        }, |ctx| app.sidebar(ctx));
        let mut text = Vec::new();
        for shape in output.shapes { text_positions(&shape.shape, &mut text); }
        text.into_iter().map(|(t, _)| t).collect()
    }
    fn explorer_key(key: egui::Key) -> Vec<egui::Event> {
        vec![egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]
    }

    fn explorer_positions(ctx: &egui::Context, app: &mut Rustable, events: Vec<egui::Event>) -> Vec<(String, f32)> {
        let time = ctx.input(|input| input.time) + 1.0 / 60.0;
        let output = ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 600.0))),
            time: Some(time), events, ..Default::default()
        }, |ctx| app.sidebar(ctx));
        let mut text = Vec::new();
        for shape in output.shapes { text_positions(&shape.shape, &mut text); }
        text
    }

    #[test]
    fn explorer_keyboard_scroll_keeps_the_cursor_row_visible_below_headings() {
        let ctx = egui::Context::default();
        crate::scroll_response::install(&ctx);
        let mut app = explorer_app(&ctx);
        app.objects = (0..80).map(|i| Object {
            name: format!("table_{i:04}"), kind: "table".into(), schema: None, display_name: None,
            metadata_error: None, columns: Vec::new(), ddl: String::new(),
        }).collect();
        app.sidebar_keys = true;
        explorer_frame(&ctx, &mut app, vec![]);
        for _ in 0..40 {
            explorer_frame(&ctx, &mut app, explorer_key(egui::Key::ArrowDown));
            explorer_frame(&ctx, &mut app, vec![]);
            explorer_frame(&ctx, &mut app, vec![]);
        }
        assert_eq!(app.sidebar_cursor.as_deref(), Some("table_0039"));
        let y = explorer_positions(&ctx, &mut app, vec![]).into_iter().find(|(t, _)| t == "table_0039").map(|(_, y)| y);
        // The row's text must be painted (not culled) and above the 600 px window bottom.
        assert!(y.is_some_and(|y| y < 590.0), "cursor row y = {y:?}");
    }

    #[test]
    fn explorer_open_table_lists_loaded_indexes_and_other_tables_offer_to_load() {
        let ctx = egui::Context::default();
        let mut app = explorer_app(&ctx);
        let mut other = app.objects[0].clone();
        other.name = "orders".into();
        app.objects.push(other);
        app.browse.table = "users".into();
        app.indexes = vec![db::Index { name: "by_age".into(), unique: false, origin: "c".into(), partial: false, columns: vec!["age".into()], ddl: String::new() }];
        for key in ["users", "orders", &explorer::group_key("users", "Indexes")] { app.sidebar_expanded.insert(key.into()); }
        explorer_frame(&ctx, &mut app, vec![]);
        let shown = explorer_frame(&ctx, &mut app, vec![]);
        assert!(shown.iter().any(|t| t.starts_with("Indexes (1)")), "{shown:?}");
        assert!(shown.iter().any(|t| t == "by_age"), "{shown:?}");
        assert_eq!(shown.iter().filter(|t| t.starts_with("Open table to load")).count(), 1, "{shown:?}");
    }

    fn explorer_open_users(ctx: &egui::Context, name: &str) -> Rustable {
        let mut app = explorer_app(ctx);
        app.objects[0].name = name.into();
        app.browse.table = name.into();
        app.indexes = vec![db::Index { name: "by_age".into(), unique: false, origin: "c".into(), partial: false, columns: vec!["age".into()], ddl: String::new() }];
        app.sidebar_keys = true;
        explorer_frame(ctx, &mut app, vec![]);
        app
    }
    fn press(ctx: &egui::Context, app: &mut Rustable, key: egui::Key) {
        explorer_frame(ctx, app, explorer_key(key));
        explorer_frame(ctx, app, vec![]);
    }

    #[test]
    fn explorer_navigation_never_decodes_keys_into_table_names() {
        for name in ["users", "my users"] {
            let ctx = egui::Context::default();
            let mut app = explorer_open_users(&ctx, name);
            press(&ctx, &mut app, egui::Key::ArrowDown); // table
            assert_eq!(app.sidebar_selection.names.iter().collect::<Vec<_>>(), vec![name]);
            press(&ctx, &mut app, egui::Key::ArrowRight); // expand table
            press(&ctx, &mut app, egui::Key::ArrowDown); // id column
            press(&ctx, &mut app, egui::Key::ArrowLeft); // column -> its table
            assert_eq!(app.sidebar_cursor.as_deref(), Some(name));
            press(&ctx, &mut app, egui::Key::ArrowDown);
            press(&ctx, &mut app, egui::Key::ArrowDown);
            press(&ctx, &mut app, egui::Key::ArrowDown); // Indexes group
            // Landing on a group must not add anything to the table selection.
            assert_eq!(app.sidebar_selection.names.iter().collect::<Vec<_>>(), vec![name]);
            press(&ctx, &mut app, egui::Key::ArrowRight);
            let group = explorer::group_key(name, "Indexes");
            assert!(app.sidebar_expanded.contains(&group), "Right must expand the group");
            press(&ctx, &mut app, egui::Key::ArrowDown); // by_age
            press(&ctx, &mut app, egui::Key::ArrowLeft); // item -> group
            assert_eq!(app.sidebar_cursor.as_deref(), Some(group.as_str()));
            press(&ctx, &mut app, egui::Key::ArrowDown);
            press(&ctx, &mut app, egui::Key::Enter);
            // Enter on an item opens its owning table, never a decoded key.
            assert_eq!(app.browse.table, name);
            assert!(app.sidebar_selection.names.iter().all(|n| n == name));
        }
    }

    #[test]
    fn explorer_keys_are_ignored_while_a_dialog_is_open() {
        let ctx = egui::Context::default();
        let mut app = explorer_app(&ctx);
        app.sidebar_keys = true;
        app.new_table = Some(NewTableDraft::new(&app.engine));
        explorer_frame(&ctx, &mut app, vec![]);
        explorer_frame(&ctx, &mut app, explorer_key(egui::Key::ArrowDown));
        assert_eq!(app.sidebar_cursor, None);
    }

    #[test]
    fn explorer_shows_columns_only_for_expanded_tables() {
        let ctx = egui::Context::default();
        let mut app = explorer_app(&ctx);
        explorer_frame(&ctx, &mut app, vec![]);
        assert!(!explorer_frame(&ctx, &mut app, vec![]).iter().any(|t| t == "id : INTEGER"));
        app.sidebar_expanded.insert("users".into());
        let shown = explorer_frame(&ctx, &mut app, vec![]);
        assert!(shown.iter().any(|t| t == "id : INTEGER"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "age : INTEGER"));
    }

    #[test]
    fn explorer_arrow_keys_expand_collapse_and_move_the_cursor() {
        let ctx = egui::Context::default();
        let mut app = explorer_app(&ctx);
        app.sidebar_keys = true;
        explorer_frame(&ctx, &mut app, vec![]);
        explorer_frame(&ctx, &mut app, explorer_key(egui::Key::ArrowDown));
        assert_eq!(app.sidebar_cursor.as_deref(), Some("users"));
        explorer_frame(&ctx, &mut app, explorer_key(egui::Key::ArrowRight));
        assert!(app.sidebar_expanded.contains("users"));
        explorer_frame(&ctx, &mut app, explorer_key(egui::Key::ArrowDown));
        assert_eq!(app.sidebar_cursor.as_deref(), Some(explorer::column_key("users", "id").as_str()));
        explorer_frame(&ctx, &mut app, explorer_key(egui::Key::ArrowLeft));
        assert_eq!(app.sidebar_cursor.as_deref(), Some("users"));
        explorer_frame(&ctx, &mut app, explorer_key(egui::Key::ArrowLeft));
        assert!(!app.sidebar_expanded.contains("users"));
    }

    #[test]
    fn sidebar_culls_offscreen_text_and_can_find_last_object() {
        let ctx = egui::Context::default();
        crate::scroll_response::install(&ctx);
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.objects = (0..200).map(|i| Object {
            name: format!("table_{i:04}"), kind: "table".into(), schema: None,
            display_name: None, metadata_error: None, columns: Vec::new(), ddl: String::new(),
        }).collect();
        let render = |app: &mut Rustable, events| {
            let output = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 600.0))),
                events, ..Default::default()
            }, |ctx| app.sidebar(ctx));
            let mut text = Vec::new();
            for shape in output.shapes { text_positions(&shape.shape, &mut text); }
            text
        };
        render(&mut app, vec![]);
        let visible = render(&mut app, vec![]);
        assert!(visible.iter().any(|(text, _)| text == "table_0000"));
        assert!(!visible.iter().any(|(text, _)| text == "table_0199"));
        assert!(visible.iter().filter(|(text, _)| text.starts_with("table_")).count() < 30);
        render(&mut app, vec![egui::Event::PointerMoved(egui::pos2(100.0, 300.0)),
            egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -10000.0), modifiers: egui::Modifiers::NONE }]);
        // Let the wheel interpolation settle before checking the final viewport.
        for _ in 0..90 { render(&mut app, vec![]); }
        let bottom = render(&mut app, vec![]);
        let (_, last_y) = bottom.iter().find(|(text, _)| text == "table_0199").expect("last table reachable by scrolling");
        let point = egui::pos2(100.0, last_y + 6.0);
        render(&mut app, vec![egui::Event::PointerMoved(point), egui::Event::PointerButton {
            pos: point, button: egui::PointerButton::Primary, pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(app.browse.table, "table_0199");
        app.pending = None;
        app.search = "table_0199".into();
        render(&mut app, vec![]);
        let filtered = render(&mut app, vec![]);
        assert!(filtered.iter().any(|(text, _)| text == "table_0199"));
    }

    #[test]
    #[ignore = "manual populated object sidebar rendering benchmark"]
    fn populated_sidebar_frame_benchmark() {
        for count in [20, 200, 2000] {
            let ctx = egui::Context::default();
            let mut app = Rustable::with_preferences(&ctx, Preferences::default());
            app.pending = None;
            app.objects = (0..count).map(|i| Object {
                name: format!("table_{i:04}"), kind: "table".into(), schema: None,
                display_name: None, metadata_error: None, columns: Vec::new(), ddl: String::new(),
            }).collect();
            let mut times = Vec::new();
            for frame in 0..120 {
                let start = std::time::Instant::now();
                let output = ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0))),
                    time: Some(frame as f64 / 120.0), ..Default::default()
                }, |ctx| app.sidebar(ctx));
                let _ = ctx.tessellate(output.shapes, output.pixels_per_point);
                if frame >= 20 { times.push(start.elapsed().as_secs_f64() * 1000.0); }
            }
            times.sort_by(f64::total_cmp);
            crate::ui_benchmark::report(&format!("sidebar/{count}"), &times);
            println!("sidebar {count} objects p50={:.3} p95={:.3} ms", times[50], times[95]);
        }
    }

    #[test]
    fn wide_inspector_virtualizes_fields_and_keeps_last_field_searchable() {
        let ctx = egui::Context::default();
        crate::scroll_response::install(&ctx);
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.inspector = true;
        app.view = View::Data;
        app.selected = Some(0);
        app.table = Arc::new(Grid {
            columns: (0..120).map(|c| format!("field_{c}")).collect(),
            rows: vec![(0..120).map(|c| Value::Text(format!("value_{c}"))).collect()],
            ..Default::default()
        });
        let render = |app: &mut Rustable, events| {
            let output = ctx.run(egui::RawInput {
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 600.0))),
                events, ..Default::default()
            }, |ctx| app.inspector(ctx));
            let mut text = Vec::new();
            for shape in output.shapes { text_positions(&shape.shape, &mut text); }
            text.into_iter().map(|(text, _)| text).collect::<Vec<_>>()
        };
        render(&mut app, vec![]);
        let initial = render(&mut app, vec![]);
        assert!(initial.iter().any(|text| text == "field_0"));
        assert!(!initial.iter().any(|text| text == "field_119"));
        assert!(initial.iter().filter(|text| text.starts_with("field_")).count() < 25);
        render(&mut app, vec![egui::Event::PointerMoved(egui::pos2(1350.0, 300.0)),
            egui::Event::MouseWheel { unit:egui::MouseWheelUnit::Point, delta:egui::vec2(0.0,-10000.0), modifiers:egui::Modifiers::NONE }]);
        // Let the wheel interpolation settle before checking the final viewport.
        for _ in 0..90 { render(&mut app, vec![]); }
        let bottom = render(&mut app, vec![]);
        assert!(bottom.iter().any(|text| text == "field_119"));
        assert!(bottom.iter().any(|text| text == "value_119"));
        app.field_search = "field_0".into();
        render(&mut app, vec![]);
        let filtered = render(&mut app, vec![]);
        assert!(filtered.iter().any(|text| text == "value_0"));
        assert!(!filtered.iter().any(|text| text == "value_119"));
    }

    #[test]
    fn inspector_input_accepts_typing_on_first_focus_and_stages_on_exit() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.safe = false;
        app.engine = "SQLite".into();
        app.inspector = true;
        app.view = View::Data;
        app.browse.table = "people".into();
        app.objects = vec![Object { name: "people".into(), kind: "table".into(), schema: None, display_name: None, metadata_error: None, columns: vec![], ddl: String::new() }];
        app.columns = vec![Column { name: "name".into(), data_type: "text".into(), not_null: false, default: String::new(), pk: true, generated: false }];
        app.table = Arc::new(Grid { columns: vec!["name".into()], rows: vec![vec![Value::Text("Alice".into())]], ..Default::default() });
        app.selected = Some(0);
        let frame = |app: &mut Rustable, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 600.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.inspector(ctx),
            )
        };
        fn text_pos(shape: &egui::Shape) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == "Alice" => {
                    Some(text.pos + egui::vec2(2.0, 6.0))
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(text_pos),
                _ => None,
            }
        }
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let pos = output.shapes.iter().find_map(|shape| text_pos(&shape.shape)).unwrap();
        for pressed in [true, false] {
            frame(&mut app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
        }
        frame(&mut app, vec![egui::Event::Text("Z".into())]);
        assert_eq!(app.edit.as_ref().unwrap().text, "ZAlice");
        assert!(app.changes.is_empty());
        assert!(app.finish_cell_edit());
        assert!(matches!(&app.changes[0], Change::Cell { value: Value::Text(value), .. } if value == "ZAlice"));
    }

    #[test]
    fn inspector_fields_stay_compact_in_a_tall_window() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.inspector = true;
        app.view = View::Data;
        app.table = Arc::new(Grid {
            columns: vec![
                "id".into(),
                "name".into(),
                "metadata".into(),
                "created_at".into(),
            ],
            rows: vec![vec![
                Value::Integer(12),
                Value::Text("Alice".into()),
                Value::Text(r#"{"source":"website"}"#.into()),
                Value::Text("2026-01-01 03:00:00".into()),
            ]],
            ..Default::default()
        });
        app.selected = Some(0);
        for _ in 0..3 {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 1000.0),
                    )),
                    ..Default::default()
                },
                |ctx| app.inspector(ctx),
            );
            let mut positions = Vec::new();
            for clipped in output.shapes {
                text_positions(&clipped.shape, &mut positions);
            }
            let y = |text: &str| positions.iter().find(|(s, _)| s == text).unwrap().1;
            for fields in ["id", "name", "metadata", "created_at"].windows(2) {
                assert!(y(fields[1]) - y(fields[0]) <= 46.0);
            }
            assert!(y("Alice") - y("12") <= 46.0);
        }
    }

    #[test]
    fn query_run_action_is_replaced_by_one_cancel_action() {
        for width in [500.0, 1280.0] {
            let ctx = egui::Context::default();
            let mut app = Rustable::with_preferences(&ctx, Preferences::default());
            app.view = View::Query;
            app.tabs[0].sql = "SELECT 1".into();
            for state in 0..4 {
                app.pending = if state == 1 || state == 2 { Some(Pending::Query(0)) } else { None };
                if state == 2 { app.request_query_cancel(&ctx); }
                let output = ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 760.0))),
                    ..Default::default()
                }, |ctx| { app.toolbar(ctx); app.workspace(ctx); });
                let mut positions = Vec::new();
                for clipped in output.shapes { text_positions(&clipped.shape, &mut positions); }
                let count = |label: &str| positions.iter().filter(|(text, _)| text == label).count();
                assert_eq!(count("Cancel"), 0);
                assert_eq!(count("Cancel query"), usize::from(state == 1));
                assert_eq!(count("Cancelling…"), usize::from(state == 2));
                assert_eq!(count("Run current"), usize::from(state == 0 || state == 3));
            }
            app.compact_panel = 1;
            assert_eq!(app.query_action_visible(&ctx), width >= 720.0);
            app.view = View::Data;
            assert!(!app.query_action_visible(&ctx));
        }
    }

    #[test]
    fn table_log_is_separate_from_editor_and_query_editor_precedes_results() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.tabs[0].sql = "SELECT '日本';\n\nSELECT 42;\n".into();
        app.tabs[0].results.push(Arc::new(Grid::default()));
        app.prefs.activity_visible = true;
        app.log_activity("SELECT 42;".into());
        let mut render = |view| {
            app.view = view;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 920.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    app.workspace(ctx);
                },
            );
            let mut positions = Vec::new();
            for clipped in output.shapes {
                text_positions(&clipped.shape, &mut positions);
            }
            positions
        };
        let table = render(View::Data);
        assert!(table.iter().any(|(s, _)| s == "SQL activity"));
        assert!(!table.iter().any(|(s, _)| s == "Run current"));
        let query = render(View::Query);
        let y = |text: &str| query.iter().find(|(s, _)| s == text).unwrap().1;
        assert!(y("1") < y("2"));
        assert!(y("2") < y("3"));
        assert!(y("3") < y("4"));
        assert!(y("4") < y("Run current"));
        assert!(y("Run current") < y("Message"));
        assert!(y("Message") < y("SQL activity"));
    }

    #[test]
    fn query_result_footer_centers_counts_and_keeps_controls_separate() {
        for width in [1200.0, 800.0, 640.0, 520.0, 330.0, 260.0] {
            let geometry = query_result_control_geometry(width);
            assert!((geometry.center.center().x - width * 0.5).abs() < 0.01);
            for rect in [geometry.left, geometry.center, geometry.right] {
                assert!(rect.left() >= 0.0 && rect.right() <= width);
                assert!(rect.bottom() + 7.0 <= geometry.height);
            }
            assert!(!geometry.left.intersects(geometry.center));
            assert!(!geometry.left.intersects(geometry.right));
            assert!(!geometry.center.intersects(geometry.right));
        }
    }

    #[test]
    fn query_result_export_fits_panel_content_and_submillisecond_time_is_visible() {
        for width in [400.0, 800.0] {
            let ctx = egui::Context::default();
            let mut app = Rustable::with_preferences(&ctx, Preferences::default());
            app.pending = None;
            app.view = View::Query;
            app.tabs[0].grid = Arc::new(Grid {
                columns: vec!["id".into()],
                elapsed: std::time::Duration::from_micros(400),
                ..Default::default()
            });
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 300.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.query_result_footer(ui));
                },
            );
            let mut texts = Vec::new();
            for clipped in &output.shapes {
                text_positions(&clipped.shape, &mut texts);
                if let egui::Shape::Text(text) = &clipped.shape
                    && text.galley.text() == "Export…" {
                    let right = text.pos.x + text.galley.size().x + 8.0;
                    assert!(right <= clipped.clip_rect.right(), "Export button escaped panel: {right} > {}", clipped.clip_rect.right());
                }
            }
            assert!(texts.iter().any(|(text, _)| text == "Export…"));
            assert!(texts.iter().any(|(text, _)| text == "0.4 ms"));
        }
    }

    #[test]
    fn query_result_message_preserves_the_selected_result() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.view = View::Query;
        app.tabs[0].grid = Arc::new(Grid { columns: vec!["id".into()], rows: vec![vec![Value::Integer(42)]], ..Default::default() });
        app.tabs[0].results = vec![Arc::default(), app.tabs[0].grid.clone()];
        app.tabs[0].result_index = 1;
        app.tabs[0].result_view = ResultView::Message;
        let selected = app.tabs[0].grid.clone();
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.query_result_message(ui));
        });
        let mut positions = Vec::new();
        for clipped in output.shapes { text_positions(&clipped.shape, &mut positions); }
        assert!(positions.iter().any(|(text, _)| text == "Statement 2 completed in 0.0 ms."));
        assert!(positions.iter().any(|(text, _)| text == "1 row returned."));
        assert!(Arc::ptr_eq(&selected, &app.tabs[0].grid));
        assert_eq!(app.tabs[0].result_index, 1);
        app.tabs[0].results.clear();
        app.tabs[0].result_error = Some("syntax error".into());
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.query_result_message(ui));
        });
        assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape,
            egui::Shape::Text(text) if text.galley.text() == "syntax error" && text.pos.x >= 22.0 && text.pos.y >= 20.0)));
        positions.clear();
        for clipped in output.shapes { text_positions(&clipped.shape, &mut positions); }
        assert!(positions.iter().any(|(text, _)| text == "syntax error"));
        assert!(!positions.iter().any(|(text, _)| text.contains("completed")));
    }

    #[test]
    fn table_controls_with_pending_changes_wrap_without_overlapping_or_clipping() {
        for width in [1200.0, 800.0, 520.0] {
            let ctx = egui::Context::default();
            let mut app = Rustable::with_preferences(&ctx, Preferences::default());
            app.pending = None;
            app.view = View::Data;
            app.prefs.activity_visible = false;
            app.changes.push(Change::Cell { original_columns: None,
                table: "t".into(),
                column: "name".into(),
                original: vec![],
                value: Value::Text("pending".into()),
            });
            let mut controls = Vec::new();
            for _ in 0..2 {
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 700.0),
                        )),
                        ..Default::default()
                    },
                    |ctx| app.workspace(ctx),
                );
                controls = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text)
                            if ["Data", "Import / Export"]
                                .contains(&text.galley.text()) && text.pos.y > 500.0 =>
                        {
                            Some((
                                text.galley.text().to_owned(),
                                egui::Rect::from_min_size(text.pos, text.galley.size()),
                            ))
                        }
                        _ => None,
                    })
                    .collect();
            }
            assert_eq!(controls.len(), 2, "width {width}: {controls:?}");
            for (index, (name, rect)) in controls.iter().enumerate() {
                assert!(
                    rect.left() >= 0.0 && rect.right() <= width && rect.bottom() <= 700.0,
                    "{width}: {name} {rect:?}"
                );
                for (other, other_rect) in controls.iter().skip(index + 1) {
                    assert!(
                        !rect.expand(2.0).intersects(other_rect.expand(2.0)),
                        "{width}: {name} overlaps {other}: {rect:?}/{other_rect:?}"
                    );
                }
            }
            if width == 1200.0 {
                let rows: Vec<_> = controls.iter().map(|(_, rect)| rect.center().y).collect();
                assert!(
                    rows.iter().all(|y| (*y - rows[0]).abs() < 5.0),
                    "wide toolbar wrapped: {rows:?}"
                );
            }
        }
    }

    #[test]
    fn table_footer_centers_status_and_anchors_navigation_across_widths() {
        for width in [1280.0, 800.0, 520.0] {
            let ctx = egui::Context::default();
            let mut app = Rustable::with_preferences(&ctx, Preferences::default());
            app.pending = None;
            app.view = View::Data;
            app.prefs.activity_visible = false;
            app.table = Arc::new(Grid {
                columns: vec!["id".into()],
                rows: vec![vec![Value::Integer(1)]],
                total_rows: Some(db::RowTotal {
                    rows: 4_312_244,
                    estimated: true,
                }),
                ..Default::default()
            });
            app.selected = Some(0);
            app.changes.push(Change::Cell { original_columns: None,
                table: "t".into(),
                column: "id".into(),
                original: vec![Value::Integer(1)],
                value: Value::Integer(2),
            });
            let expected = "1 of ~4,312,244 rows selected";
            assert_eq!(table_status_label(0, &app.table, 1), expected);
            let mut status_rect = egui::Rect::NOTHING;
            let mut filters_rect = egui::Rect::NOTHING;
            let mut last_button = egui::Rect::NOTHING;
            for _ in 0..2 {
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 700.0),
                        )),
                        ..Default::default()
                    },
                    |ctx| app.workspace(ctx),
                );
                for shape in &output.shapes {
                    match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == expected => {
                            status_rect = egui::Rect::from_min_size(text.pos, text.galley.size())
                        }
                        egui::Shape::Mesh(mesh)
                            if mesh.vertices.iter().all(|v| v.pos.y > 500.0) =>
                        {
                            let rect = egui::Rect::from_points(
                                &mesh.vertices.iter().map(|v| v.pos).collect::<Vec<_>>(),
                            );
                            let texture = |name| {
                                ctx.try_load_texture(
                                    &format!("bytes://lucide/{name}.svg"),
                                    egui::TextureOptions::LINEAR,
                                    egui::load::SizeHint::Width(18),
                                )
                                .ok()
                                .and_then(|poll| match poll {
                                    egui::load::TexturePoll::Ready { texture } => Some(texture.id),
                                    _ => None,
                                })
                            };
                            if Some(mesh.texture_id) == texture("search") {
                                filters_rect = rect;
                            }
                            if Some(mesh.texture_id) == texture("chevron-right") {
                                last_button = rect;
                            }
                        }
                        _ => {}
                    }
                }
            }
            assert!(
                status_rect.is_finite(),
                "missing centered status at {width}"
            );
            assert!(
                (status_rect.center().x - width * 0.5).abs() < 12.0,
                "status not centered at {width}: {status_rect:?}"
            );
            assert!(last_button.is_finite(), "missing navigation at {width}");
            assert!(
                width - last_button.right() < 35.0,
                "navigation not right anchored at {width}: {last_button:?}"
            );
            assert!(
                !status_rect.expand(3.0).intersects(filters_rect),
                "status overlaps right controls at {width}"
            );
        }
    }

    #[test]
    fn new_query_uses_available_height_until_it_has_results() {
        for os in [
            egui::os::OperatingSystem::Mac,
            egui::os::OperatingSystem::Windows,
            egui::os::OperatingSystem::Nix,
        ] {
            let ctx = egui::Context::default();
            ctx.set_os(os);
            let mut app = Rustable::with_preferences(&ctx, Preferences::default());
            app.pending = None;
            app.view = View::Query;
            app.tabs[0].sql.clear();
            app.tabs[0].results.clear();
            app.prefs.activity_visible = false;
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 850.0),
                    )),
                    ..Default::default()
                },
                |ctx| app.workspace(ctx),
            );
            let action_rect = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing action {label}"))
            };
            let run = action_rect("Run current");
            let favorite = action_rect("Save");
            let file = action_rect("File");
            let status = action_rect("Line 1, column 1");
            assert!(
                (status.center().y - run.center().y).abs() < 2.0,
                "status and actions share a baseline"
            );
            assert!(status.right() < run.left());
            assert!(favorite.right() < file.left() && file.right() < run.left());
            let run_button = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == BLUE && rect.rect.contains(run.center()) =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("run button background");
            assert!(
                run_button.right() > 1230.0,
                "run action must align with the right edge on {os:?}: {run_button:?}"
            );
            let mut positions = Vec::new();
            for shape in output.shapes {
                text_positions(&shape.shape, &mut positions);
            }
            assert!(!positions.iter().any(|(text, _)| text == "Message"));
            let run_y = positions
                .iter()
                .find(|(text, _)| text == "Run current")
                .unwrap()
                .1;
            assert!(run_y > 650.0, "editor left unused vertical space: {run_y}");
            assert!(run_y < 850.0, "run controls escaped viewport: {run_y}");
        }
    }

    #[test]
    fn query_text_stays_anchored_when_results_appear() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.view = View::Query;
        app.prefs.activity_visible = false;
        app.tabs[0].sql = "SELECT 47 AS anchor_check".into();
        let frame = |app: &mut Rustable| {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 850.0),
                    )),
                    ..Default::default()
                },
                |ctx| app.workspace(ctx),
            );
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text)
                        if text.galley.text() == "SELECT 47 AS anchor_check" =>
                    {
                        Some(text.pos)
                    }
                    _ => None,
                })
                .expect("query text")
        };
        frame(&mut app);
        let before = frame(&mut app);
        app.pending = Some(Pending::Query(0));
        for _ in 0..3 { assert_eq!(frame(&mut app), before, "starting a query must not shift the text"); }
        app.pending = None;
        app.tabs[0].results.push(Arc::new(Grid::default()));
        for _ in 0..3 { assert_eq!(frame(&mut app), before, "results must not shift the text"); }
        app.error = Some("query failed".into());
        app.tabs[0].result_error = app.error.clone();
        app.tabs[0].result_view = ResultView::Message;
        for _ in 0..3 { assert_eq!(frame(&mut app), before, "errors must not shift the text"); }
        app.connections = false;
        for _ in 0..2 {
            let output = ctx.run(Default::default(), |ctx| {
                app.workspace(ctx);
                app.workspace_error_toast(ctx);
            });
            let mut texts = Vec::new();
            for clipped in output.shapes { text_positions(&clipped.shape, &mut texts); }
            assert_eq!(texts.iter().filter(|(text, _)| text == "query failed").count(), 1);
            assert!(!texts.iter().any(|(text, _)| text == "Unable to complete action"));
        }

    }

    #[test]
    fn results_do_not_grow_editor_on_successive_frames() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.view = View::Query;
        app.prefs.activity_visible = true;
        app.tabs[0].results.push(Arc::new(Grid::default()));
        let mut result_y = Vec::new();
        for _ in 0..30 {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 920.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    app.workspace(ctx);
                },
            );
            let mut positions = Vec::new();
            for clipped in output.shapes {
                text_positions(&clipped.shape, &mut positions);
            }
            let y = positions
                .iter()
                .find(|(s, _)| s == "Run current")
                .unwrap()
                .1;
            result_y.push(y);
        }
        assert!(
            (result_y[29] - result_y[2]).abs() < 1.0,
            "editor grew: {result_y:?}"
        );
        assert!(result_y[29] < 500.0, "results crowded out: {result_y:?}");
    }

    #[test]
    fn activity_panel_keeps_dragged_height_after_release_and_content_changes() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.prefs.activity_visible = true;
        let id = egui::Id::new((egui::ViewportId::ROOT, "activity-log-pane"));
        let frame = |app: &mut Rustable, events| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.activity_panel(ui));
                },
            );
            egui::containers::panel::PanelState::load(&ctx, id)
                .unwrap()
                .rect
        };
        let initial = frame(&mut app, vec![]);
        assert!(app.prefs.pane_sizes.activity.is_none());
        let handle = initial.center_top();
        frame(&mut app, vec![egui::Event::PointerMoved(handle)]);
        frame(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: handle,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let target = handle - egui::vec2(0.0, 120.0);
        frame(&mut app, vec![egui::Event::PointerMoved(target)]);
        let dragged = frame(&mut app, vec![]);
        assert!(dragged.height() > initial.height() + 100.0);
        assert_eq!(app.prefs.pane_sizes.activity, Some(dragged.height()));
        let encoded = serde_json::to_string(&app.prefs).unwrap();
        let restored: Preferences = serde_json::from_str(&encoded).unwrap();
        assert_eq!(restored.pane_sizes.activity, Some(dragged.height()));
        frame(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: target,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        for content in [Some("A short entry"), None, Some("Another entry")] {
            app.activity.clear();
            if let Some(content) = content {
                app.log_activity(content.into());
            }
            for _ in 0..3 {
                let settled = frame(&mut app, vec![]);
                assert!(
                    (settled.height() - dragged.height()).abs() < 1.0,
                    "resized panel snapped from {} to {}",
                    dragged.height(),
                    settled.height()
                );
            }
        }
    }

    #[test]
    fn activity_is_bounded_and_connection_settings_are_independent() {
        let text = "🙂".repeat(4000);
        let clipped = bounded_log_text(&text);
        assert!(clipped.len() < 8250);
        assert!(clipped.ends_with("[log truncated]"));
        assert!(activity_description(&Command::RefreshSchema, crate::sql::Dialect::Sqlite).is_none());
        assert!(activity_description(&Command::SelectSchema("public".into()), crate::sql::Dialect::Postgres).is_none());
        assert!(activity_description(&Command::Open(None), crate::sql::Dialect::Sqlite).is_none());
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        for i in 0..300 {
            app.log_activity(format!("entry {i}"));
        }
        assert_eq!(app.activity.len(), 200);
        assert!(app.activity.back().unwrap().ends_with("entry 299"));
        app.prefs.connection_styles.insert(
            "a.sqlite".into(),
            ConnectionStyle {
                environment: "Production".into(),
                color: [180, 0, 0],
            },
        );
        assert_eq!(
            app.prefs
                .connection_styles
                .get("a.sqlite")
                .unwrap()
                .environment,
            "Production"
        );
        assert!(!app.prefs.connection_styles.contains_key("b.sqlite"));
    }
}

#[cfg(test)]
mod find_editor_tests {
    use super::*;
    fn frame(ctx: &egui::Context, app: &mut Rustable, events: Vec<egui::Event>) {
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.query_editor(ui));
            },
        );
    }
    #[test]
    fn replace_all_is_one_editor_undo_step() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.tabs[0].sql = "SELECT '日本', '日本';".into();
        frame(&ctx, &mut app, vec![]);
        app.tabs[0].search.needle = "日本".into();
        app.tabs[0].search.replacement = "🙂".into();
        app.tabs[0].search.action = Some(crate::find::Action::All);
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.tabs[0].sql, "SELECT '🙂', '🙂';");
        frame(&ctx, &mut app, vec![]);
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::Z,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
        );
        assert_eq!(app.tabs[0].sql, "SELECT '日本', '日本';");
    }
}

#[cfg(test)]
mod review_recovery_tests {
    use super::*;
    fn text_rect(shape: &egui::Shape, text: &str) -> Option<egui::Rect> {
        match shape {
            egui::Shape::Text(s) if s.galley.job.text == text => {
                Some(egui::Rect::from_min_size(s.pos, s.galley.size()))
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| text_rect(s, text)),
            _ => None,
        }
    }
    #[test]
    fn staged_structure_changes_read_as_plain_sentences() {
        let t = || "users".to_string();
        assert_eq!(describe_change(&Change::CreateIndex { table: t(), name: "by_name".into(),
            columns: vec![("name".into(), false), ("id".into(), true)], unique: true }).unwrap(),
            "Add unique index by_name on name, id DESC");
        assert_eq!(describe_change(&Change::DropIndex { table: t(), name: "id_index".into() }).unwrap(), "Remove index id_index");
        assert_eq!(describe_change(&Change::RenameColumn { table: t(), from: "name".into(), to: "full_name".into() }).unwrap(),
            "Rename column name → full_name");
        assert_eq!(describe_change(&Change::AlterColumn { table: t(), column: "name".into(), data_type: Some("VARCHAR(80)".into()),
            not_null: Some(true), default: Some(Some(Value::Text("x".into()))) }).unwrap(),
            "Change column name: type VARCHAR(80), NOT NULL, default 'x'");
        assert_eq!(describe_change(&Change::AlterColumn { table: t(), column: "age".into(), data_type: None,
            not_null: Some(false), default: Some(None) }).unwrap(), "Change column age: nullable, no default");
        assert_eq!(describe_change(&Change::AddColumn { table: t(), definition: crate::db::ColumnDefinition { name: "bio".into(),
            data_type: "TEXT".into(), not_null: false, default: None } }).unwrap(), "Add column bio TEXT");
        assert!(describe_change(&Change::DeleteRow { table: t(), original: vec![] }).is_none(), "row edits are not structure changes");
    }

    #[test]
    fn staged_structure_panel_removes_only_the_clicked_change() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.connections = false;
        app.pending = None;
        app.browse.table = "users".into();
        app.changes = vec![
            Change::DropIndex { table: "users".into(), name: "id_index".into() },
            Change::RenameColumn { table: "users".into(), from: "name".into(), to: "full_name".into() },
        ];
        let mut render = |events: Vec<egui::Event>| panel_frame(&ctx, &mut app, events);
        render(vec![]);
        let output = render(vec![]);
        assert!(output.shapes.iter().any(|s| text_rect(&s.shape, "2 staged structure changes").is_some()), "panel header");
        // The first Remove button belongs to the first row (Remove index id_index).
        let mut removes: Vec<egui::Rect> = output.shapes.iter().filter_map(|s| text_rect(&s.shape, "Remove")).collect();
        removes.sort_by(|a, b| a.top().total_cmp(&b.top()));
        let pos = removes.first().expect("Remove control").center();
        for pressed in [true, false] {
            render(vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }]);
        }
        assert_eq!(app.changes, vec![Change::RenameColumn { table: "users".into(), from: "name".into(), to: "full_name".into() }]);
    }

    fn create_orders() -> Change {
        Change::CreateTable { table: "orders".into(), columns: vec![crate::db::ColumnDefinition { name: "id".into(), data_type: "INTEGER".into(),
            not_null: true, default: None }], primary_key: vec!["id".into()] }
    }
    fn dialog_frame(ctx: &egui::Context, app: &mut Rustable, events: Vec<egui::Event>) -> egui::FullOutput {
        let time = ctx.input(|input| input.time) + 1.0 / 60.0;
        ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
            time: Some(time), events, ..Default::default()
        }, |ctx| app.windows(ctx))
    }
    fn click_dialog_text(ctx: &egui::Context, app: &mut Rustable, label: &str) {
        // A window is sized on its first frames and only then drawn.
        for _ in 0..3 { dialog_frame(ctx, app, vec![]); }
        let output = dialog_frame(ctx, app, vec![]);
        let pos = output.shapes.iter().find_map(|s| text_rect(&s.shape, label)).unwrap_or_else(|| panic!("{label} not shown: {}", output.shapes.len())).center();
        for pressed in [true, false] {
            dialog_frame(ctx, app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }]);
        }
    }
    fn shows_text(output: &egui::FullOutput, part: &str) -> bool {
        fn walk(shape: &egui::Shape, part: &str) -> bool {
            match shape {
                egui::Shape::Text(s) => s.galley.job.text.contains(part),
                egui::Shape::Vec(shapes) => shapes.iter().any(|s| walk(s, part)),
                _ => false,
            }
        }
        output.shapes.iter().any(|s| walk(&s.shape, part))
    }
    fn sqlite_app(ctx: &egui::Context, changes: Vec<Change>) -> Rustable {
        let mut app = panel_app(ctx, changes);
        app.engine = "SQLite".into();
        app.objects = vec![Object { schema: None, display_name: None, metadata_error: None, columns: Vec::new(),
            name: "users".into(), kind: "table".into(), ddl: String::new() }];
        app
    }

    #[test]
    fn table_changes_read_as_plain_sentences() {
        assert_eq!(describe_change(&create_orders()).unwrap(), "Create table orders (1 column)");
        assert_eq!(describe_change(&Change::RenameTable { table: "\"public\".\"users\"".into(), to: "people".into() }).unwrap(), "Rename table public.users → people");
        assert_eq!(describe_change(&Change::RenameTable { table: "users".into(), to: "people".into() }).unwrap(), "Rename table users → people");
    }

    #[test]
    fn new_table_preview_matches_the_engine_dialect() {
        let columns = vec![
            NewTableColumn { name: "id".into(), data_type: "INT".into(), not_null: true, default: String::new(), pk: true },
            NewTableColumn { name: "note".into(), data_type: "VARCHAR(20)".into(), not_null: false, default: "it's".into(), pk: false },
        ];
        assert_eq!(new_table_preview("MySQL", "`t`", &columns), "CREATE TABLE `t` (\n  `id` INT NOT NULL,\n  `note` VARCHAR(20) DEFAULT 'it''s',\n  PRIMARY KEY (`id`)\n) ENGINE=InnoDB;");
        assert_eq!(new_table_preview("SQLite", "\"t\"", &columns[..1]), "CREATE TABLE \"t\" (\n  \"id\" INT NOT NULL,\n  PRIMARY KEY (\"id\")\n);");
    }

    #[test]
    fn new_table_dialog_stages_a_create_table_and_refuses_taken_names() {
        let ctx = egui::Context::default();
        let mut app = sqlite_app(&ctx, vec![]);
        let mut draft = NewTableDraft::new("SQLite");
        draft.name = "users".into();
        app.new_table = Some(draft);
        click_dialog_text(&ctx, &mut app, "Stage table");
        assert!(app.changes.is_empty() && app.new_table.as_ref().is_some_and(|d| d.error.is_some()), "an existing name is refused in place");
        app.new_table.as_mut().unwrap().name = "orders".into();
        dialog_frame(&ctx, &mut app, vec![]);
        let output = dialog_frame(&ctx, &mut app, vec![]);
        assert!(shows_text(&output, "CREATE TABLE \"orders\""), "live DDL preview");
        click_dialog_text(&ctx, &mut app, "Stage table");
        assert_eq!(app.changes, vec![create_orders()]);
        assert!(app.new_table.is_none());
    }

    #[test]
    fn rename_dialog_stages_a_rename() {
        let ctx = egui::Context::default();
        let mut app = sqlite_app(&ctx, vec![]);
        app.table_rename = Some(RenameTableDraft { table: "users".into(), current: "users".into(), to: "people".into(), error: None });
        click_dialog_text(&ctx, &mut app, "Stage rename");
        assert_eq!(app.changes, vec![Change::RenameTable { table: "users".into(), to: "people".into() }]);
        assert!(app.table_rename.is_none());
    }

    #[test]
    fn staged_new_table_is_listed_and_applicable_from_another_tables_changes_tab() {
        let ctx = egui::Context::default();
        let mut app = sqlite_app(&ctx, vec![create_orders()]);
        panel_frame(&ctx, &mut app, vec![]);
        let output = panel_frame(&ctx, &mut app, vec![]);
        assert!(shows_text(&output, "Create table orders (1 column)") && shows_text(&output, "Other tables"));
        click_text(&ctx, &mut app, "Review & apply…");
        assert!(app.pending.is_some(), "the reviewed SQL is requested for the new table even though another table is open");
    }

    #[test]
    fn sidebar_plus_opens_the_new_table_dialog_only_when_staging_is_allowed() {
        let ctx = egui::Context::default();
        let mut app = sqlite_app(&ctx, vec![]);
        let mut frame = |app: &mut Rustable, events: Vec<egui::Event>| {
            let time = ctx.input(|input| input.time) + 1.0 / 60.0;
            ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
                time: Some(time), events, ..Default::default()
            }, |ctx| app.sidebar(ctx))
        };
        let mut press_plus = |app: &mut Rustable| {
            frame(app, vec![]);
            let output = frame(app, vec![]);
            let pos = output.shapes.iter().find_map(|s| text_rect(&s.shape, "+")).expect("+ beside the Tables heading").center();
            for pressed in [true, false] {
                frame(app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }]);
            }
        };
        app.safe = true;
        press_plus(&mut app);
        assert!(app.new_table.is_none(), "Safe mode blocks staging, so the dialog does not open");
        app.safe = false;
        press_plus(&mut app);
        assert!(app.new_table.is_some());
    }

    #[test]
    fn a_staged_table_change_blocks_apply_and_column_or_index_staging() {
        let ctx = egui::Context::default();
        let index = Change::CreateIndex { table: "users".into(), name: "by_id".into(), columns: vec![("id".into(), false)], unique: false };
        let mut app = sqlite_app(&ctx, vec![create_orders(), index]);
        click_text(&ctx, &mut app, "Review & apply…");
        assert!(app.pending.is_none(), "table changes are applied on their own, so apply stays disabled");
        // Staging more structure edits is refused while a table change is staged.
        let mut app = sqlite_app(&ctx, vec![Change::RenameTable { table: "users".into(), to: "people".into() }]);
        app.index_draft = Some(IndexDraft { table: "users".into(), name: "by_id".into(), available_columns: vec!["id".into()],
            keys: vec![("id".into(), false)], unique: false, replaces: None });
        click_dialog_text(&ctx, &mut app, "Stage index");
        assert_eq!(app.changes.len(), 1, "no index was staged");
        assert!(app.error.as_deref().is_some_and(|e| e.contains("creat") || e.contains("renam")));
        assert!(app.index_draft.is_some(), "the draft stays open");
    }

    #[test]
    fn new_table_defaults_keep_text_exact() {
        let column = |default: &str| NewTableColumn { name: "c".into(), data_type: "TEXT".into(), not_null: false, default: default.into(), pk: false };
        assert_eq!(column("007").default_value(), Some(Value::Text("007".into())));
        assert_eq!(column("1e5").default_value(), Some(Value::Text("1e5".into())));
        assert_eq!(column("'12'").default_value(), Some(Value::Text("12".into())));
        assert_eq!(column("'NULL'").default_value(), Some(Value::Text("NULL".into())));
        assert_eq!(column("'it''s'").default_value(), Some(Value::Text("it's".into())));
        assert_eq!(column("12").default_value(), Some(Value::Integer(12)));
        assert_eq!(column("1.5").default_value(), Some(Value::Real(1.5)));
        assert_eq!(column("NULL").default_value(), Some(Value::Null));
        assert_eq!(column("").default_value(), None);
        assert!(new_table_preview("SQLite", "\"t\"", &[column("007")]).contains("DEFAULT '007'"));
    }

    fn panel_app(ctx: &egui::Context, changes: Vec<Change>) -> Rustable {
        let mut app = Rustable::with_preferences(ctx, Preferences::default());
        // Let the startup command finish: the worker channel is bounded, so a
        // command still in flight would make the next dispatch fail under load.
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while app.pending.is_some() && Instant::now() < deadline {
            app.poll();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(app.pending.is_none(), "startup command did not finish");
        app.connections = false;
        app.safe = false;
        app.browse.table = "users".into();
        app.changes = changes;
        app
    }
    fn panel_frame(ctx: &egui::Context, app: &mut Rustable, events: Vec<egui::Event>) -> egui::FullOutput {
        // Fixed 60 fps time steps: wall-clock gaps under a loaded parallel test run
        // can exceed egui's click duration and turn a click into a long press.
        let time = ctx.input(|input| input.time) + 1.0 / 60.0;
        ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
            time: Some(time), events, ..Default::default()
        }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| app.staged_structure_panel(ui)); })
    }
    fn click_text(ctx: &egui::Context, app: &mut Rustable, label: &str) {
        panel_frame(ctx, app, vec![]);
        let output = panel_frame(ctx, app, vec![]);
        let pos = output.shapes.iter().find_map(|s| text_rect(&s.shape, label)).unwrap_or_else(|| panic!("{label} not shown")).center();
        for pressed in [true, false] {
            panel_frame(ctx, app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }]);
        }
    }

    fn index_frame(ctx: &egui::Context, app: &mut Rustable, events: Vec<egui::Event>, held: egui::Modifiers) -> egui::FullOutput {
        let time = ctx.input(|input| input.time) + 1.0 / 60.0;
        ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
            time: Some(time), events, modifiers: held, ..Default::default()
        }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| { app.index_view(ui); }); })
    }
    fn index_click(ctx: &egui::Context, app: &mut Rustable, label: &str, button: egui::PointerButton, modifiers: egui::Modifiers) {
        index_frame(ctx, app, vec![], PLAIN);
        let output = index_frame(ctx, app, vec![], PLAIN);
        let pos = output.shapes.iter().find_map(|s| text_rect(&s.shape, label)).unwrap_or_else(|| panic!("{label} not shown")).center();
        for pressed in [true, false] {
            index_frame(ctx, app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button, pressed, modifiers }], modifiers);
        }
    }
    fn index_shows(ctx: &egui::Context, app: &mut Rustable, label: &str) -> bool {
        index_frame(ctx, app, vec![], PLAIN);
        index_frame(ctx, app, vec![], PLAIN).shapes.iter().any(|s| text_rect(&s.shape, label).is_some())
    }
    fn index_app(changes: Vec<Change>, ctx: &egui::Context) -> Rustable {
        let mut app = panel_app(ctx, changes);
        app.engine = "MySQL".into();
        app.objects = vec![crate::db::Object { schema: None, display_name: None, metadata_error: None, columns: vec![],
            name: "users".into(), kind: "table".into(), ddl: String::new() }];
        let index = |name: &str, origin: &str| crate::db::Index { name: name.into(), unique: false, origin: origin.into(),
            partial: false, columns: vec!["name".into()], ddl: String::new() };
        app.indexes = vec![index("PRIMARY", "pk"), index("by_a", "c"), index("by_b", "c")];
        app
    }
    const PLAIN: egui::Modifiers = egui::Modifiers::NONE;
    const PRIMARY: egui::PointerButton = egui::PointerButton::Primary;

    #[test]
    fn ctrl_click_selects_several_indexes_and_one_click_stages_every_drop() {
        let ctx = egui::Context::default();
        let mut app = index_app(vec![], &ctx);
        index_click(&ctx, &mut app, "by_a", PRIMARY, egui::Modifiers::COMMAND);
        index_click(&ctx, &mut app, "by_b", PRIMARY, egui::Modifiers::COMMAND);
        index_click(&ctx, &mut app, "− Index", PRIMARY, PLAIN);
        assert_eq!(app.changes, vec![
            Change::DropIndex { table: "users".into(), name: "by_a".into() },
            Change::DropIndex { table: "users".into(), name: "by_b".into() },
        ]);
    }

    #[test]
    fn edit_follows_the_one_remaining_selected_index() {
        let ctx = egui::Context::default();
        let mut app = index_app(vec![], &ctx);
        let ctrl = egui::Modifiers::COMMAND;
        index_click(&ctx, &mut app, "by_a", PRIMARY, PLAIN);
        index_click(&ctx, &mut app, "by_b", PRIMARY, ctrl);
        index_click(&ctx, &mut app, "by_b", PRIMARY, ctrl);
        index_click(&ctx, &mut app, "Edit index…", PRIMARY, PLAIN);
        assert_eq!(app.index_draft.as_ref().and_then(|d| d.replaces.clone()), Some("by_a".to_string()));
    }

    #[test]
    fn shift_click_without_an_anchor_still_enables_drop() {
        let ctx = egui::Context::default();
        let mut app = index_app(vec![], &ctx);
        index_click(&ctx, &mut app, "by_b", PRIMARY, egui::Modifiers::SHIFT);
        index_click(&ctx, &mut app, "− Index", PRIMARY, PLAIN);
        assert_eq!(app.changes, vec![Change::DropIndex { table: "users".into(), name: "by_b".into() }]);
    }

    #[test]
    fn right_click_revert_unstages_a_pending_create_row() {
        let ctx = egui::Context::default();
        let create = Change::CreateIndex { table: "users".into(), name: "fresh".into(), columns: vec![("name".into(), false)], unique: false };
        let mut app = index_app(vec![create], &ctx);
        assert!(index_shows(&ctx, &mut app, "+ fresh") && index_shows(&ctx, &mut app, "Pending"), "pending row");
        assert!(index_shows(&ctx, &mut app, "View changes") && index_shows(&ctx, &mut app, "1 pending change"), "compact bar");
        index_click(&ctx, &mut app, "+ fresh", egui::PointerButton::Secondary, PLAIN);
        index_click(&ctx, &mut app, "Revert change", PRIMARY, PLAIN);
        assert!(app.changes.is_empty());
    }

    #[test]
    fn reverting_a_modified_index_removes_both_halves_and_dropped_rows_show_state() {
        let ctx = egui::Context::default();
        let edit = vec![
            Change::DropIndex { table: "users".into(), name: "by_a".into() },
            Change::CreateIndex { table: "users".into(), name: "by_a".into(), columns: vec![("name".into(), true)], unique: true },
            Change::DropIndex { table: "users".into(), name: "by_b".into() },
        ];
        let mut app = index_app(edit, &ctx);
        assert!(index_shows(&ctx, &mut app, "Modified") && index_shows(&ctx, &mut app, "2 pending changes"));
        index_click(&ctx, &mut app, "by_a", egui::PointerButton::Secondary, PLAIN);
        index_click(&ctx, &mut app, "Revert change", PRIMARY, PLAIN);
        assert_eq!(app.changes, vec![Change::DropIndex { table: "users".into(), name: "by_b".into() }]);
        index_click(&ctx, &mut app, "by_b", egui::PointerButton::Secondary, PLAIN);
        index_click(&ctx, &mut app, "Revert change", PRIMARY, PLAIN);
        assert!(app.changes.is_empty());
    }

    fn structure_frame(ctx: &egui::Context, app: &mut Rustable, events: Vec<egui::Event>, held: egui::Modifiers) -> egui::FullOutput {
        let time = ctx.input(|input| input.time) + 1.0 / 60.0;
        ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
            time: Some(time), events, modifiers: held, ..Default::default()
        }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| { app.structure(ui); }); })
    }
    fn structure_click(ctx: &egui::Context, app: &mut Rustable, label: &str, button: egui::PointerButton, modifiers: egui::Modifiers) {
        structure_frame(ctx, app, vec![], PLAIN);
        let output = structure_frame(ctx, app, vec![], PLAIN);
        let pos = output.shapes.iter().find_map(|s| text_rect(&s.shape, label)).unwrap_or_else(|| panic!("{label} not shown")).center();
        for pressed in [true, false] {
            structure_frame(ctx, app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button, pressed, modifiers }], modifiers);
        }
    }
    fn structure_shows(ctx: &egui::Context, app: &mut Rustable, label: &str) -> bool {
        structure_frame(ctx, app, vec![], PLAIN);
        structure_frame(ctx, app, vec![], PLAIN).shapes.iter().any(|s| text_rect(&s.shape, label).is_some())
    }
    fn structure_app(changes: Vec<Change>, ctx: &egui::Context) -> Rustable {
        let mut app = index_app(changes, ctx);
        let column = |name: &str| crate::db::Column { name: name.into(), data_type: "TEXT".into(), not_null: false, default: String::new(), pk: false, generated: false };
        app.columns = vec![column("id"), column("name"), column("email")];
        app
    }

    #[test]
    fn structure_shows_staged_rename_amber_and_right_click_reverts_it() {
        let ctx = egui::Context::default();
        let rename = Change::RenameColumn { table: "users".into(), from: "name".into(), to: "full_name".into() };
        let mut app = structure_app(vec![rename], &ctx);
        assert!(structure_shows(&ctx, &mut app, "name → full_name"), "old → new name cell");
        assert!(structure_shows(&ctx, &mut app, "1 pending change") && structure_shows(&ctx, &mut app, "View changes"), "compact bar");
        assert!(!structure_shows(&ctx, &mut app, "Review & apply…"), "big panel is gone");
        structure_click(&ctx, &mut app, "name → full_name", egui::PointerButton::Secondary, PLAIN);
        structure_click(&ctx, &mut app, "Revert change", PRIMARY, PLAIN);
        assert!(app.changes.is_empty());
    }

    #[test]
    fn structure_appends_pending_added_columns_and_reverts_them() {
        let ctx = egui::Context::default();
        let add = Change::AddColumn { table: "users".into(), definition: crate::db::ColumnDefinition { name: "age".into(), data_type: "INT".into(), not_null: true, default: None } };
        let mut app = structure_app(vec![add], &ctx);
        assert!(structure_shows(&ctx, &mut app, "+ age") && structure_shows(&ctx, &mut app, "INT"));
        structure_click(&ctx, &mut app, "+ age", egui::PointerButton::Secondary, PLAIN);
        structure_click(&ctx, &mut app, "Revert change", PRIMARY, PLAIN);
        assert!(app.changes.is_empty());
    }

    #[test]
    fn minus_column_stages_a_drop_for_every_selected_column() {
        let ctx = egui::Context::default();
        let rename = Change::RenameColumn { table: "users".into(), from: "name".into(), to: "full_name".into() };
        let mut app = structure_app(vec![rename], &ctx);
        structure_click(&ctx, &mut app, "id", PRIMARY, PLAIN);
        structure_click(&ctx, &mut app, "name → full_name", PRIMARY, egui::Modifiers::COMMAND);
        structure_click(&ctx, &mut app, "− Column", PRIMARY, PLAIN);
        // A staged edit of a dropped column is replaced by the drop.
        assert_eq!(app.changes, vec![
            Change::DropColumn { table: "users".into(), column: "id".into() },
            Change::DropColumn { table: "users".into(), column: "name".into() },
        ]);
    }

    #[test]
    fn shift_select_and_minus_column_only_touch_visible_columns() {
        let ctx = egui::Context::default();
        let mut app = structure_app(vec![], &ctx);
        structure_click(&ctx, &mut app, "id", PRIMARY, PLAIN);
        app.structure_search = "mail".into();
        structure_click(&ctx, &mut app, "email", PRIMARY, egui::Modifiers::SHIFT);
        structure_click(&ctx, &mut app, "− Column", PRIMARY, PLAIN);
        assert_eq!(app.changes, vec![Change::DropColumn { table: "users".into(), column: "email".into() }]);
    }

    #[test]
    fn minus_column_is_disabled_for_sqlite() {
        let ctx = egui::Context::default();
        let mut app = structure_app(vec![], &ctx);
        app.engine = "SQLite".into();
        structure_click(&ctx, &mut app, "id", PRIMARY, PLAIN);
        structure_click(&ctx, &mut app, "− Column", PRIMARY, PLAIN);
        assert!(app.changes.is_empty());
    }

    #[test]
    fn a_column_with_a_staged_drop_cannot_be_renamed_or_altered() {
        let ctx = egui::Context::default();
        let drop = Change::DropColumn { table: "users".into(), column: "name".into() };
        let mut app = structure_app(vec![drop.clone()], &ctx);
        app.stage_column_nullability(1, true);
        app.rename = Some(("name".into(), "other".into()));
        app.rename_inline = true;
        assert!(!app.finish_inline_rename());
        assert_eq!(app.changes, vec![drop]);
    }

    fn dialog_click(ctx: &egui::Context, app: &mut Rustable, label: &str) {
        let mut run = |app: &mut Rustable, events: Vec<egui::Event>| {
            let time = ctx.input(|input| input.time) + 1.0 / 60.0;
            ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
                time: Some(time), events, ..Default::default()
            }, |ctx| app.windows(ctx))
        };
        run(app, vec![]);
        let output = run(app, vec![]);
        let pos = output.shapes.iter().find_map(|s| text_rect(&s.shape, label)).unwrap_or_else(|| panic!("{label} not shown")).center();
        for pressed in [true, false] {
            run(app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button: PRIMARY, pressed, modifiers: PLAIN }]);
        }
    }

    #[test]
    fn open_rename_and_alter_dialogs_refuse_to_stage_for_a_dropped_column() {
        let ctx = egui::Context::default();
        let drop = Change::DropColumn { table: "users".into(), column: "name".into() };
        let mut app = structure_app(vec![drop.clone()], &ctx);
        app.rename = Some(("name".into(), "other".into()));
        app.rename_inline = false;
        dialog_click(&ctx, &mut app, "Stage rename");
        assert_eq!(app.changes, vec![drop.clone()]);
        app.alter_column = Some(AlterDraft { table: "users".into(), column: "name".into(), data_type: "TEXT".into(), original_type: "TEXT".into(),
            not_null: true, original_not_null: false, default_kind: 0, default_text: String::new(), error: None });
        dialog_click(&ctx, &mut app, "Stage column changes");
        assert_eq!(app.changes, vec![drop]);
    }

    #[test]
    fn dropped_column_is_described() {
        assert_eq!(describe_change(&Change::DropColumn { table: "users".into(), column: "age".into() }).as_deref(), Some("Remove column age"));
    }

    fn staged_pair() -> Vec<Change> {
        vec![
            Change::DropIndex { table: "users".into(), name: "id_index".into() },
            Change::RenameColumn { table: "users".into(), from: "name".into(), to: "full_name".into() },
        ]
    }

    #[test]
    fn staged_structure_footer_sits_right_below_the_list() {
        let ctx = egui::Context::default();
        let mut app = panel_app(&ctx, staged_pair());
        panel_frame(&ctx, &mut app, vec![]);
        let output = panel_frame(&ctx, &mut app, vec![]);
        let top = |label: &str| output.shapes.iter().find_map(|s| text_rect(&s.shape, label)).unwrap_or_else(|| panic!("{label} not shown")).top();
        let gap = top("Review & apply…") - top("2 staged structure changes");
        assert!(gap < 200.0, "footer is {gap}px below the header");
    }

    fn plan_with(sql: &str) -> crate::db::ChangePlan {
        crate::db::ChangePlan { statements: vec![crate::db::PlannedStatement { sql: sql.into(), parameters: vec![], expected_rows: None }], ..Default::default() }
    }

    #[test]
    fn previewing_sql_never_opens_the_review() {
        let ctx = egui::Context::default();
        let mut app = panel_app(&ctx, staged_pair());
        click_text(&ctx, &mut app, "Preview SQL");
        let Some(Pending::PlanPreview(previewed)) = app.pending.take() else { panic!("preview not requested") };
        assert_eq!(previewed, staged_pair());
        app.receive_plan(plan_with("ALTER TABLE users DROP INDEX id_index"), Some(Pending::PlanPreview(previewed)));
        assert!(app.review.is_none() && app.pending.is_none());
        let (changes, sql) = app.changes_preview.clone().expect("preview stored");
        assert_eq!(changes, staged_pair());
        assert_eq!(sql, vec!["ALTER TABLE users DROP INDEX id_index".to_string()]);
    }

    #[test]
    fn stale_sql_preview_is_hidden_when_the_staged_list_changes() {
        let ctx = egui::Context::default();
        let mut app = panel_app(&ctx, staged_pair());
        app.receive_plan(plan_with("SELECT 'preview-marker'"), Some(Pending::PlanPreview(staged_pair())));
        panel_frame(&ctx, &mut app, vec![]);
        let shown = |app: &mut Rustable| panel_frame(&ctx, app, vec![]).shapes.iter()
            .any(|s| text_rect(&s.shape, "SELECT 'preview-marker'").is_some());
        assert!(shown(&mut app), "current preview is shown");
        app.changes.pop();
        assert!(!shown(&mut app), "stale preview must be hidden");
    }

    #[test]
    fn stale_preview_error_is_hidden_when_the_staged_list_changes() {
        let ctx = egui::Context::default();
        let mut app = panel_app(&ctx, staged_pair());
        app.changes_preview_error = Some((staged_pair(), "boom-error".into()));
        panel_frame(&ctx, &mut app, vec![]);
        let shown = |app: &mut Rustable| panel_frame(&ctx, app, vec![]).shapes.iter().any(|s| text_rect(&s.shape, "boom-error").is_some());
        assert!(shown(&mut app), "current error is shown");
        app.changes.pop();
        assert!(!shown(&mut app), "stale error must be hidden");
    }

    #[test]
    fn changes_tab_still_defers_for_a_dirty_draft_but_not_for_staged_changes() {
        let ctx = egui::Context::default();
        let mut app = panel_app(&ctx, staged_pair());
        app.change_table_view(View::Changes);
        assert!(app.view == View::Changes && app.navigation_confirmation.is_none());
        app.change_table_view(View::Data);
        assert!(app.view == View::Data && app.navigation_confirmation.is_none());
        app.rename_inline = true;
        app.rename = Some(("a".into(), "b".into()));
        app.change_table_view(View::Changes);
        assert!(app.view == View::Data && app.navigation_confirmation.is_some(), "dirty draft must still prompt");
    }

    #[test]
    fn changes_view_opens_without_fetching_and_reports_row_edits() {
        let ctx = egui::Context::default();
        let mut app = panel_app(&ctx, vec![Change::DeleteRow { table: "users".into(), original: vec![] }]);
        app.change_table_view(View::Changes);
        assert!(app.view == View::Changes && app.navigation_confirmation.is_none(), "no discard prompt");
        let output = ctx.run(Default::default(), |ctx| { app.workspace(ctx); });
        assert!(app.pending.is_none(), "opening Changes must not issue a command");
        let has = |label: &str| output.shapes.iter().any(|s| text_rect(&s.shape, label).is_some());
        assert!(has("1 row edits staged · review them from the Data view"));
    }

    #[test]
    fn staged_structure_apply_always_opens_the_sql_review() {
        let ctx = egui::Context::default();
        let mut app = panel_app(&ctx, vec![Change::DropIndex { table: "users".into(), name: "id_index".into() }]);
        click_text(&ctx, &mut app, "Review & apply…");
        // Plan(false) means preview: the SQL review opens instead of applying directly.
        assert!(matches!(app.pending, Some(Pending::Plan(false))), "pending = {:?}", app.pending.is_some());
    }

    #[test]
    fn save_reviews_structure_changes_and_applies_row_edits_directly() {
        let ctx = egui::Context::default();
        let drop = || Change::DropColumn { table: "users".into(), column: "name".into() };
        let row = || Change::DeleteRow { table: "users".into(), original: vec![] };
        let mut app = panel_app(&ctx, vec![drop()]);
        app.save_changes(false);
        assert!(matches!(app.pending, Some(Pending::Plan(false))), "structure save must open the review, never apply");
        let mut app = panel_app(&ctx, vec![row()]);
        app.save_changes(false);
        assert!(matches!(app.pending, Some(Pending::Plan(true))), "row-edit save keeps applying");
        let mut app = panel_app(&ctx, vec![drop(), row()]);
        app.save_changes(false);
        assert!(app.pending.is_none() && app.error.is_some(), "mixed batch must not apply");
    }

    #[test]
    fn staged_structure_apply_waits_while_other_changes_are_staged() {
        let ctx = egui::Context::default();
        let mut app = panel_app(&ctx, vec![
            Change::DropIndex { table: "users".into(), name: "id_index".into() },
            Change::DeleteRow { table: "users".into(), original: vec![Value::Integer(1)] },
        ]);
        click_text(&ctx, &mut app, "Review & apply…");
        assert!(app.pending.is_none(), "must not plan a batch that mixes row edits with structure changes");
    }

    #[test]
    fn staged_index_edit_is_one_row_and_removed_as_a_pair() {
        let ctx = egui::Context::default();
        let mut app = panel_app(&ctx, vec![
            Change::DropIndex { table: "users".into(), name: "id_index".into() },
            Change::CreateIndex { table: "users".into(), name: "id_index".into(), columns: vec![("name".into(), false)], unique: false },
        ]);
        panel_frame(&ctx, &mut app, vec![]);
        let output = panel_frame(&ctx, &mut app, vec![]);
        assert!(output.shapes.iter().any(|s| text_rect(&s.shape, "1 staged structure change").is_some()), "an edit is one change");
        assert!(output.shapes.iter().any(|s| text_rect(&s.shape, "Edit index id_index: Add index id_index on name").is_some()));
        click_text(&ctx, &mut app, "Remove");
        assert!(app.changes.is_empty(), "both halves of the edit are unstaged together");
    }

    #[test]
    fn destructive_sql_confirmation_highlights_cancel_not_drop() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.connections = false;
        app.destructive_confirm = Some(DestructiveRun { tab_id: 0, invalidate_tables: vec!["users".into()],
            sql: "DROP TABLE users".into(), source: (String::new(), 0), findings: Vec::new(), skip_for_session: false });
        let mut shapes = Vec::new();
        for frame in 0..3 {
            shapes = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 720.0))),
                time: Some(frame as f64), ..Default::default()
            }, |ctx| app.destructive_confirmation(ctx)).shapes;
        }
        let accent = ctx.style().visuals.selection.bg_fill;
        assert!(crate::session_windows::launcher_tests::filled_behind(&shapes, "Cancel", accent), "Cancel is the primary button");
        let error = ctx.style().visuals.error_fg_color;
        assert!(!crate::session_windows::launcher_tests::filled_behind(&shapes, "Drop 1 table", error), "Drop is not a filled call to action");
    }

    fn mysql_app(ctx: &egui::Context, changes: Vec<Change>) -> Rustable {
        let mut app = panel_app(ctx, changes);
        app.engine = "MySQL".into();
        let object = |name: &str| Object { schema: None, display_name: None, metadata_error: None, columns: Vec::new(),
            name: name.into(), kind: "table".into(), ddl: String::new() };
        app.objects = vec![object("users"), object("orders")];
        app.columns = vec![db::Column { name: "id".into(), data_type: "int".into(), not_null: true, default: String::new(), pk: true, generated: false },
            db::Column { name: "order_id".into(), data_type: "int".into(), not_null: false, default: String::new(), pk: false, generated: false }];
        app
    }
    fn fk_draft(name: &str) -> ForeignKeyDraft {
        ForeignKeyDraft { name: name.into(), ref_table: "orders".into(), pairs: vec![("order_id".into(), "id".into())], on_delete: 1, on_update: 3, error: None }
    }

    #[test]
    fn foreign_key_changes_read_as_plain_sentences() {
        let add = Change::AddForeignKey { table: "users".into(), name: "fk_o".into(), columns: vec!["order_id".into()], ref_table: "\"public\".\"orders\"".into(),
            ref_columns: vec!["id".into()], on_delete: "CASCADE".into(), on_update: "NO ACTION".into() };
        assert_eq!(describe_change(&add).unwrap(), "Add foreign key fk_o (order_id) → public.orders(id) ON DELETE CASCADE ON UPDATE NO ACTION");
        assert_eq!(describe_change(&Change::DropForeignKey { table: "users".into(), name: "fk_o".into() }).unwrap(), "Remove foreign key fk_o");
    }

    #[test]
    fn staging_a_foreign_key_validates_before_pushing() {
        let ctx = egui::Context::default();
        let mut app = mysql_app(&ctx, vec![]);
        app.stage_foreign_key(&fk_draft("fk_o")).unwrap();
        assert_eq!(app.changes, vec![Change::AddForeignKey { table: "users".into(), name: "fk_o".into(), columns: vec!["order_id".into()],
            ref_table: "orders".into(), ref_columns: vec!["id".into()], on_delete: "CASCADE".into(), on_update: "NO ACTION".into() }]);
        assert!(app.stage_foreign_key(&fk_draft("FK_O")).is_err(), "names are unique per table");
        let mut missing = fk_draft("x"); missing.ref_table = "nope".into();
        assert!(app.stage_foreign_key(&missing).is_err());
        let mut blank = fk_draft("y"); blank.pairs[0].1 = "  ".into();
        assert!(app.stage_foreign_key(&blank).is_err());
        let mut unknown = fk_draft("z"); unknown.pairs[0].0 = "ghost".into();
        assert!(app.stage_foreign_key(&unknown).is_err());
        assert!(app.stage_foreign_key(&fk_draft("")).is_err());
        assert_eq!(app.changes.len(), 1, "failed attempts stage nothing");
    }

    #[test]
    fn foreign_keys_are_refused_for_sqlite_and_while_a_table_change_is_staged() {
        let ctx = egui::Context::default();
        let mut app = sqlite_app(&ctx, vec![]);
        assert!(app.stage_foreign_key(&fk_draft("fk_o")).unwrap_err().contains("SQLite"));
        let mut app = mysql_app(&ctx, vec![create_orders()]);
        assert!(app.stage_foreign_key(&fk_draft("fk_o")).is_err());
        app.stage_foreign_key_drop("fk_old");
        assert_eq!(app.changes, vec![create_orders()]);
    }

    /// One frame of the central panel (a button standing for the table behind the dialog) plus every dialog.
    fn modify_frame(ctx: &egui::Context, app: &mut Rustable, events: Vec<egui::Event>, behind: &mut bool) -> egui::FullOutput {
        let time = ctx.input(|input| input.time) + 1.0 / 60.0;
        ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0))),
            time: Some(time), events, ..Default::default()
        }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { if ui.button("Behind").clicked() { *behind = true; } });
            app.windows(ctx);
        })
    }
    fn modify_click(ctx: &egui::Context, app: &mut Rustable, label: &str) -> bool {
        let mut behind = false;
        modify_frame(ctx, app, vec![], &mut behind);
        let output = modify_frame(ctx, app, vec![], &mut behind);
        let pos = output.shapes.iter().find_map(|s| text_rect(&s.shape, label)).unwrap_or_else(|| panic!("{label} not shown")).center();
        for pressed in [true, false] {
            modify_frame(ctx, app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }], &mut behind);
        }
        behind
    }
    fn drop_orders_index() -> Change { Change::DropIndex { table: "orders".into(), name: "o_idx".into() } }

    #[test]
    fn cancel_in_the_dialog_keeps_changes_staged_for_other_tables() {
        let ctx = egui::Context::default();
        let mut app = mysql_app(&ctx, vec![]);
        app.open_modify_table("users".into());
        app.stage_foreign_key(&fk_draft("fk_o")).unwrap();
        app.changes.push(drop_orders_index());
        modify_click(&ctx, &mut app, "Cancel");
        assert!(app.modify_table.is_none(), "Cancel closes the dialog");
        assert_eq!(app.changes, vec![drop_orders_index()], "only the dialog's own staged edits are removed");
    }

    #[test]
    fn cancel_does_not_leave_the_cancelled_edits_undoable() {
        let ctx = egui::Context::default();
        let mut app = mysql_app(&ctx, vec![]);
        app.open_modify_table("users".into());
        app.stage_foreign_key(&fk_draft("fk_o")).unwrap();
        modify_click(&ctx, &mut app, "Cancel");
        assert!(app.changes.is_empty());
        app.restore_change_history(false);
        assert!(app.changes.is_empty(), "Undo after Cancel must not bring the cancelled edits back");
        app.restore_change_history(true);
        assert!(app.changes.is_empty(), "nor Redo");
    }

    #[test]
    fn switching_tables_under_the_dialog_cancels_it() {
        let ctx = egui::Context::default();
        let mut app = mysql_app(&ctx, vec![]);
        app.open_modify_table("users".into());
        app.stage_foreign_key(&fk_draft("fk_o")).unwrap();
        app.changes.push(drop_orders_index());
        app.browse.table = "orders".into();
        let mut behind = false;
        modify_frame(&ctx, &mut app, vec![], &mut behind);
        assert!(app.modify_table.is_none());
        assert_eq!(app.changes, vec![drop_orders_index()], "the dialog's edits are cancelled, others kept");
    }

    #[test]
    fn the_dialog_blocks_clicks_on_the_page_behind_it() {
        let ctx = egui::Context::default();
        let mut app = mysql_app(&ctx, vec![]);
        assert!(modify_click(&ctx, &mut app, "Behind"), "without the dialog the page is clickable");
        app.open_modify_table("users".into());
        assert!(!modify_click(&ctx, &mut app, "Behind"), "with the dialog open the click must not reach the page");
    }

    #[test]
    fn a_foreign_key_cannot_reuse_the_name_of_one_being_dropped() {
        let ctx = egui::Context::default();
        let mut app = mysql_app(&ctx, vec![]);
        app.foreign_keys = vec![db::foreign_keys::ForeignKey { name: "fk_old".into(), table: "orders".into(), schema: None,
            columns: vec!["order_id".into()], referenced_columns: vec!["id".into()] }];
        app.stage_foreign_key_drop("fk_old");
        let error = app.stage_foreign_key(&fk_draft("fk_old")).unwrap_err();
        assert!(error.contains("being removed"), "{error}");
        assert_eq!(app.changes.len(), 1);
    }

    #[test]
    fn modify_table_dialog_lists_tabs_and_cancel_restores_what_was_staged() {
        let ctx = egui::Context::default();
        let kept = Change::DropIndex { table: "users".into(), name: "id_index".into() };
        let mut app = mysql_app(&ctx, vec![kept.clone()]);
        app.open_modify_table("users".into());
        app.stage_foreign_key(&fk_draft("fk_o")).unwrap();
        let mut shapes = Vec::new();
        for frame in 0..4 {
            shapes = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0))),
                time: Some(frame as f64), ..Default::default()
            }, |ctx| app.windows(ctx)).shapes;
        }
        let has = |label: &str| shapes.iter().any(|s| text_rect(&s.shape, label).is_some());
        for label in ["Modify table", "Columns", "Indexes", "Foreign keys", "Refresh preview", "Done", "Cancel"] { assert!(has(label), "{label} not shown"); }
        let title = shapes.iter().find_map(|s| text_rect(&s.shape, "Modify table")).unwrap();
        assert!((title.center().x - 960.0).abs() < 40.0, "centered");
        let stage = shapes.iter().find_map(|s| text_rect(&s.shape, "Done")).unwrap();
        assert!(stage.right() - title.center().x > 300.0, "the dialog is about 760px wide");
        let modify = app.modify_table.take().expect("still open");
        app.cancel_modify_table(modify);
        assert_eq!(app.changes, vec![kept], "Cancel unstages what the dialog staged");
    }

    #[test]
    fn schema_dialog_is_centered_and_wide_enough() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.connections = false;
        // An editable base table with Safe mode off, so the stage action is enabled.
        app.engine = "SQLite".into();
        app.safe = false;
        app.pending = None;
        app.browse.table = "users".into();
        app.objects = vec![Object { schema: None, display_name: None, metadata_error: None, columns: Vec::new(),
            name: "users".into(), kind: "table".into(), ddl: String::new() }];
        app.index_draft = Some(IndexDraft { table: "users".into(), name: "users_id_idx".into(),
            available_columns: vec!["id".into(), "name".into()], keys: vec![("id".into(), false)],
            unique: false, replaces: None });
        let mut shapes = Vec::new();
        for frame in 0..4 {
            shapes = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0))),
                time: Some(frame as f64), ..Default::default()
            }, |ctx| app.windows(ctx)).shapes;
        }
        let title = shapes.iter().find_map(|shape| text_rect(&shape.shape, "Create index")).expect("dialog title");
        assert!((title.center().x - 960.0).abs() < 40.0, "title at x={}", title.center().x);
        assert!((title.center().y - 540.0).abs() < 300.0, "dialog should be vertically centered, title at y={}", title.center().y);
        let cancel = shapes.iter().find_map(|shape| text_rect(&shape.shape, "Cancel")).expect("Cancel button");
        let stage = shapes.iter().find_map(|shape| text_rect(&shape.shape, "Stage index")).expect("Stage button");
        assert!(stage.right() - title.center().x > 240.0, "dialog should be at least ~520px wide");
        assert!((cancel.center().y - stage.center().y).abs() < 1.0 && stage.left() > cancel.right(), "footer: Cancel then Stage");
        assert!(crate::session_windows::launcher_tests::filled_behind(&shapes, "Stage index", ctx.style().visuals.selection.bg_fill),
            "the stage action is the primary button");
    }

    #[test]
    fn review_actions_share_a_footer_with_save_on_the_right() {
        for width in [640.0, 1440.0] {
            let ctx = egui::Context::default();
            let mut app = Rustable::with_preferences(&ctx, Preferences::default());
            app.connections = false;
            app.review = Some(ChangePlan::default());
            app.submit_changes(true);
            let mut output = None;
            for _ in 0..3 {
                output = Some(ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0))),
                    ..Default::default()
                }, |ctx| app.protection_confirmation(ctx)));
            }
            let shapes = output.unwrap().shapes;
            let rect = |text| {
                shapes
                    .iter()
                    .find_map(|shape| text_rect(&shape.shape, text))
                    .unwrap()
            };
            let back = rect("Cancel");
            let save = rect("Send");
            assert!((back.center().y - save.center().y).abs() < 1.0);
            assert!(save.left() > back.right());
            assert!(save.right() <= width);
            assert!(rect("SQL preview").bottom() < save.top());
        }
    }

}

#[cfg(test)]
mod tab_lifecycle_tests {
    use super::*;
    use eframe::Storage;
    #[derive(Default)]
    struct MemoryStorage(std::collections::HashMap<String, String>);
    impl eframe::Storage for MemoryStorage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.into(), value);
        }
        fn flush(&mut self) {}
    }

    #[test]
    fn session_roundtrip_keeps_only_first_editor_and_its_dirty_baseline() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft.sql");
        std::fs::write(&path, "SELECT 1;").unwrap();
        let mut tab = QueryTab::new("SELECT 2;".into());
        tab.saved(path.clone(), "SELECT 1;".into());
        app.tabs = vec![tab, QueryTab::new("SELECT 'closed';".into())];
        app.close_tab(1);
        let mut storage = MemoryStorage::default();
        eframe::App::save(&mut app, &mut storage);
        let prefs: Preferences = eframe::get_value(&storage, "workspace").unwrap();
        assert!(prefs.queries.is_empty());
        let mut restored = Rustable::with_preferences(&ctx, prefs);
        assert_eq!(restored.tabs[0].source_path.as_ref(), Some(&path));
        assert_eq!(restored.tabs[0].sql, "SELECT 2;");
        assert!(restored.tabs[0].dirty);
        let baseline = restored.tabs[0].saved_sql.as_ref().unwrap();
        assert_eq!(baseline.as_str(), "SELECT 1;");
        std::fs::write(&path, "SELECT 'external';").unwrap();
        assert!(
            crate::script_file::write_checked(
                &path,
                &restored.tabs[0].sql,
                Some(baseline),
                &std::sync::atomic::AtomicBool::new(false)
            )
            .is_err()
        );
        assert_eq!(restored.tabs.len(), 1);
        assert!(restored.closed_tabs.is_empty());
        restored.reopen_tab();
        assert_eq!(restored.tabs[restored.tab].sql, "SELECT 2;");
    }

    #[test]
    fn new_tab_preserves_closed_last_document_across_restart() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        let path = PathBuf::from("last-draft.sql");
        let mut tab = QueryTab::new("SELECT 'unsaved';".into());
        tab.saved(path.clone(), "SELECT 'saved';".into());
        app.tabs = vec![tab];
        app.close_tab(0);
        app.new_tab();
        assert_eq!(app.tabs.len(), 1);
        assert!(app.tabs[0].sql.is_empty());
        assert_eq!(app.closed_tabs.len(), 1);
        let mut storage = MemoryStorage::default();
        eframe::App::save(&mut app, &mut storage);
        let prefs = eframe::get_value(&storage, "workspace").unwrap();
        let mut restored = Rustable::with_preferences(&ctx, prefs);
        restored.reopen_tab();
        let recovered = &restored.tabs[restored.tab];
        assert!(recovered.open);
        assert!(recovered.dirty);
        assert_eq!(recovered.source_path.as_ref(), Some(&path));
        assert_eq!(recovered.sql, "SELECT 'unsaved';");
        assert_eq!(recovered.saved_sql.as_deref().unwrap(), "SELECT 'saved';");
        assert!(restored.closed_tabs.is_empty());
    }

    #[test]
    fn closed_first_editor_remains_scratchpad_when_other_tabs_are_active() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.tabs = vec![QueryTab::new("SELECT 'first';".into()), QueryTab::new("SELECT 'temporary';".into())];
        app.close_tab(0);
        for _ in 0..25 {
            app.new_tab();
            app.close_tab(app.tab);
        }
        let documents = app.recovery_documents();
        assert_eq!(documents.len(), 1);
        assert_eq!(documents[0].sql, "SELECT 'first';");
        let mut storage = MemoryStorage::default();
        eframe::App::save(&mut app, &mut storage);
        let prefs = eframe::get_value(&storage, "workspace").unwrap();
        let mut restored = Rustable::with_preferences(&ctx, prefs);
        restored.open_sql();
        assert_eq!(restored.tabs.len(), 1);
        assert_eq!(restored.tabs[0].sql, "SELECT 'first';");
    }

    #[test]
    fn empty_first_editor_does_not_promote_a_temporary_tab() {
        let mut app = Rustable::with_preferences(&egui::Context::default(), Preferences::default());
        app.tabs = vec![QueryTab::new(String::new()), QueryTab::new("SELECT 'temporary';".into())];
        let documents = app.recovery_documents();
        assert_eq!(documents.len(), 1);
        assert!(documents[0].sql.is_empty());
        let mut storage = MemoryStorage::default();
        eframe::App::save(&mut app, &mut storage);
        let prefs: Preferences = eframe::get_value(&storage, "workspace").unwrap();
        assert_eq!(prefs.documents.len(), 1);
        assert!(prefs.documents[0].sql.is_empty());
        assert!(prefs.closed_documents.is_empty());
    }

    #[test]
    fn legacy_sessions_migrate_and_clean_files_do_not_duplicate_baselines() {
        let ctx = egui::Context::default();
        let mut storage = MemoryStorage::default();
        // Actual legacy RON shape: new fields must deserialize with defaults.
        storage.set_string("workspace", "(queries:[\"SELECT 7;\"])".into());
        let prefs: Preferences = eframe::get_value(&storage, "workspace").unwrap();
        let mut app = Rustable::with_preferences(&ctx, prefs);
        assert_eq!(app.tabs[0].sql, "SELECT 7;");
        app.tabs[0].saved(PathBuf::from("clean.sql"), "SELECT 7;".into());
        app.tabs[0].open = false;
        eframe::App::save(&mut app, &mut storage);
        let prefs: Preferences = eframe::get_value(&storage, "workspace").unwrap();
        assert_eq!(prefs.documents.len(), 1);
        assert!(prefs.documents[0].saved_sql.is_none());
        let restored = Rustable::with_preferences(&ctx, prefs);
        assert!(!restored.tabs[0].open);
        assert!(!restored.tabs[0].dirty);
        assert_eq!(
            restored.tabs[0].source_path,
            Some(PathBuf::from("clean.sql"))
        );
        assert_eq!(restored.tabs[0].saved_sql.as_deref().unwrap(), "SELECT 7;");
    }

    #[test]
    fn fresh_workspace_has_no_sql_tab_until_requested() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_optional_connection(&ctx, Preferences::default(), None, None);
        assert!(app.tabs.iter().all(|tab| !tab.open));
        assert!(app.tabs[0].sql.is_empty());
        app.new_tab();
        assert_eq!(app.tabs.iter().filter(|tab| tab.open).count(), 1);
        assert!(app.closed_tabs.is_empty());
        app.new_tab();
        assert_eq!(app.tabs.iter().filter(|tab| tab.open).count(), 2);
        let launcher = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        assert!(launcher.tabs.iter().all(|tab| !tab.open));
    }

    #[test]
    fn script_save_snapshot_and_reopen_preserve_unsaved_edits() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        let mut tab = QueryTab::new("SELECT 1;".into());
        let id = tab.id;
        let path = PathBuf::from("query.sql");
        tab.saved(path.clone(), "SELECT 1;".into());
        assert!(!tab.dirty);
        tab.sql = "SELECT 2;".into();
        tab.refresh_dirty();
        assert!(tab.dirty);
        // A save finishing after another edit only marks its captured snapshot saved.
        tab.saved(path.clone(), "SELECT 1;".into());
        assert!(tab.dirty);
        tab.sql = "SELECT 1;".into();
        tab.refresh_dirty();
        assert!(!tab.dirty);
        app.tabs.push(tab);
        app.close_tab(1);
        app.reopen_tab();
        let tab = &app.tabs[app.tab];
        assert_eq!(tab.id, id);
        assert_eq!(tab.source_path, Some(path));
        assert_eq!(tab.saved_sql.as_deref().unwrap(), "SELECT 1;");
    }
    #[test]
    fn tab_switch_prompts_for_valid_or_invalid_drafts_and_cancel_preserves_them() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.view = View::Data;
        app.edit = Some(CellEdit {
            bulk_rows: vec![],
            bulk_changed: false, undo_initialized: false,
            insert_id: None,
            advance: 0,
            table: "customers".into(),
            row: vec![Value::Integer(1)],
            original_value: Value::Integer(1),
            column: "id".into(),
            text: "invalid integer".into(),
            kind: 1,
            focus: false,
            inspector: true,
        });
        let count = app.tabs.len();
        app.new_tab();
        assert_eq!(app.tabs.len(), count);
        assert!(app.navigation_confirmation.is_some());
        app.resolve_navigation(false);
        assert!(app.view == View::Data);
        assert!(app.edit.as_ref().unwrap().focus);
        assert!(app.changes.is_empty());
        app.edit.as_mut().unwrap().text = "42".into();
        app.show_query();
        assert!(app.view == View::Data);
        assert!(app.navigation_confirmation.is_some());
        app.resolve_navigation(true);
        assert!(app.view == View::Query);
        assert!(app.edit.is_none());
        assert!(app.changes.is_empty());
    }

    #[test]
    fn inactive_tab_close_preserves_active_identity_and_row_selection() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.tabs = vec![
            QueryTab::new("one".into()),
            QueryTab::new("two".into()),
            QueryTab::new("three".into()),
        ];
        app.activate_query(1);
        let active_id = app.tabs[1].id;
        app.selected = Some(7);
        app.close_tab(0);
        assert_eq!(app.tabs[app.tab].id, active_id);
        assert_eq!(app.selected, Some(7));
        app.close_tab(1);
        assert_eq!(app.tabs[app.tab].id, active_id);
        assert_eq!(app.selected, Some(7));
        app.close_tab(0);
        assert_eq!(app.selected, None);
        assert!(app.view == View::Data);
    }

    #[test]
    fn editor_activation_clears_selection_only_when_changing_source() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.selected = Some(12);
        app.show_query();
        assert_eq!(app.selected, None);
        app.selected = Some(2);
        app.show_query();
        assert_eq!(app.selected, Some(2));
        app.browse.table = "customers".into();
        app.close_table_tab();
        assert_eq!(app.selected, Some(2));
        assert!(app.view == View::Query);
        app.new_tab();
        assert_eq!(app.selected, None);
        app.selected = Some(3);
        app.activate_query(0);
        assert_eq!(app.selected, None);
        assert!(app.tabs[0].focus_editor);
    }

    #[test]
    fn closing_last_query_hides_it_and_editor_shortcut_restores_draft() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.tabs = vec![QueryTab::new("SELECT 42;".into())];
        app.tab = 0;
        app.show_query();
        app.close_tab(0);
        assert!(!app.tabs[0].open);
        assert!(app.view == View::Data);
        app.show_query();
        assert!(app.tabs[0].open);
        assert_eq!(app.tabs[0].sql, "SELECT 42;");
        app.browse.table = "customers".into();
        app.view = View::Data;
        app.close_table_tab();
        assert!(app.browse.table.is_empty());
        assert!(app.view == View::Query);
        app.close_tab(0);
        app.new_tab();
        assert_eq!(app.tabs.len(), 1);
        assert!(app.tabs[0].sql.is_empty());
    }
}

#[cfg(test)]
mod close_workspace_keyboard_tests {
    use super::*;

    fn command_w(ctx: &egui::Context, app: &mut Rustable) -> bool {
        let output = ctx.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::W,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                }],
                ..Default::default()
            },
            |ctx| app.workspace_shortcuts(ctx),
        );
        output.viewport_output.values().any(|viewport| {
            viewport
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::Close))
        })
    }

    #[test]
    fn command_w_closes_tabs_then_only_requests_window_close_when_empty() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.tabs = vec![
            QueryTab::new("SELECT 1;".into()),
            QueryTab::new("SELECT 2;".into()),
        ];
        app.tab = 1;
        app.view = View::Query;
        app.browse.table = "customers".into();
        assert!(!command_w(&ctx, &mut app));
        assert_eq!(app.closed_tabs[0].sql, "SELECT 2;");
        assert!(!command_w(&ctx, &mut app));
        assert!(!app.tabs[0].open);
        assert!(!command_w(&ctx, &mut app));
        assert!(app.browse.table.is_empty());
        assert!(app.selected.is_none());
        assert!(command_w(&ctx, &mut app));
        let recovered = app.recovery_documents();
        assert!(recovered.iter().any(|document| document.sql == "SELECT 1;"));
        assert_eq!(recovered.len(), 1);
    }

    #[test]
    fn command_w_empty_workspace_routes_close_through_session_confirmation() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.tabs[0].open = false;
        app.view = View::Data;
        app.browse.table.clear();
        app.pending = Some(Pending::Query(0));
        assert!(command_w(&ctx, &mut app));
        app.pending = None;
        app.changes.push(Change::Cell { original_columns: None,
            table: "customers".into(),
            column: "name".into(),
            original: vec![],
            value: Value::Text("pending".into()),
        });
        assert!(command_w(&ctx, &mut app));
        assert_eq!(app.changes.len(), 1);
        app.changes.clear();
        assert!(command_w(&ctx, &mut app));
    }
}

#[cfg(test)]
mod csv_review_keyboard_tests {
    use super::*;
    fn wait_for_worker(app: &mut Rustable) {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while app.pending.is_some() {
            assert!(Instant::now() < deadline, "worker timed out");
            app.poll();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    fn setup(ctx: &egui::Context) -> Rustable {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        std::io::Write::write_all(&mut file, b"id\n1\n").unwrap();
        let preview = db::csv_preview::load(
            file.path(),
            Default::default(),
            None,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
        let mut app = Rustable::with_preferences(ctx, Preferences::default());
        wait_for_worker(&mut app);
        app.csv_review = Some((
            db::csv_import::Request {
                schema: None,
                source: preview.source.clone().unwrap(),
                options: preview.options,
                table: "test".into(),
                columns: vec![],
                destinations: vec![],
                empty_as_null: false,
                postgres_inserts: false,
            },
            vec![],
        ));
        app.csv_preview = Some(preview);
        app
    }
    fn key(ctx: &egui::Context, app: &mut Rustable, key: egui::Key, modifiers: egui::Modifiers) {
        let _ = ctx.run(
            egui::RawInput {
                modifiers: egui::Modifiers::NONE,
                events: vec![
                    egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    },
                    egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: false,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ctx| {
                app.workspace_shortcuts(ctx);
                app.csv_import_review(ctx);
            },
        );
    }
    #[test]
    fn review_owns_shortcuts_and_escape_preserves_mapping() {
        let ctx = egui::Context::default();
        let mut app = setup(&ctx);
        let tabs = app.tabs.len();
        app.safe = true; // Exercise the internal read-only guard explicitly.
        for k in [
            egui::Key::T,
            egui::Key::W,
            egui::Key::E,
            egui::Key::Enter,
            egui::Key::S,
        ] {
            key(&ctx, &mut app, k, egui::Modifiers::COMMAND);
            assert!(app.csv_review.is_some()); // Safe mode blocks confirmation.
            assert!(app.pending.is_none());
            assert_eq!(app.tabs.len(), tabs);
        }
        app.safe = false;
        key(
            &ctx,
            &mut app,
            egui::Key::Enter,
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        );
        assert!(app.csv_review.is_some());
        assert!(app.pending.is_none());
        key(&ctx, &mut app, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(app.csv_review.is_none());
        assert!(app.csv_preview.is_some());
    }
    #[test]
    fn confirmation_obeys_busy_guard_and_mac_command_chord() {
        for k in [egui::Key::Enter, egui::Key::S] {
            let ctx = egui::Context::default();
            let mut app = setup(&ctx);
            app.safe = false;
            app.pending = Some(Pending::Query(0));
            let modifiers = egui::Modifiers {
                command: true,
                mac_cmd: true,
                ..Default::default()
            };
            key(&ctx, &mut app, k, modifiers);
            assert!(app.csv_review.is_some());
            app.pending = None;
            key(&ctx, &mut app, k, modifiers);
            assert!(app.csv_review.is_some());
            assert!(matches!(app.pending, Some(Pending::Import)));
            key(&ctx, &mut app, egui::Key::Escape, egui::Modifiers::NONE);
            assert!(app.csv_review.is_some());
        }
    }
    #[test]
    fn unsupported_engine_import_shortcuts_keep_review_without_dispatching() {
        for engine in ["Redis", "Unknown"] {
            for shortcut in [egui::Key::Enter, egui::Key::S] {
                let ctx = egui::Context::default();
                let mut app = setup(&ctx);
                app.engine = engine.into();
                app.safe = false;
                let modifiers = egui::Modifiers { command:true, mac_cmd:true, ..Default::default() };
                key(&ctx, &mut app, shortcut, modifiers);
                assert!(app.csv_review.is_some(), "{engine} review remains available");
                assert!(app.pending.is_none(), "{engine} must not dispatch an unsupported import");
            }
        }
    }
    #[test]
    #[ignore = "requires disposable MySQL/MariaDB fixture"]
    fn live_mysql_csv_review_imports_and_retains_failed_mapping() {
        use ::mysql::prelude::Queryable;
        let port = std::env::var("RUSTABLE_MYSQL_TEST_PORT").unwrap().parse().unwrap();
        assert!([43316,43317].contains(&port));
        let config = crate::connection::MysqlConfig { host:"127.0.0.1".into(),port,
            user:"rustable".into(),password:"rustable-test-only".into(),
            database:"rustable_test".into(),tls:false,..Default::default() };
        let mut observer = ::mysql::Conn::new(::mysql::OptsBuilder::default()
            .ip_or_hostname(Some("127.0.0.1")).tcp_port(port).user(Some("rustable"))
            .pass(Some("rustable-test-only")).db_name(Some("rustable_test"))).unwrap();
        observer.query_drop("DROP TABLE IF EXISTS ui_csv_probe").unwrap();
        observer.query_drop("CREATE TABLE ui_csv_probe(id INT PRIMARY KEY,label VARCHAR(40)) ENGINE=InnoDB").unwrap();
        let ctx = egui::Context::default();
        let mut app = Rustable::with_initial_connection(&ctx,Preferences::default(),Command::OpenMysql(config),None);
        wait_for_worker(&mut app);
        assert!(app.supports_csv_import());
        assert!(matches!(app.engine.as_str(),"MySQL" | "MariaDB"));
        app.safe = false;
        for (id,shortcut) in [(1,egui::Key::Enter),(2,egui::Key::S)] {
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(),format!("label,id\n日本,{id}\n")).unwrap();
            app.dispatch(Command::PreviewCsv {path:file.path().into(),options:Default::default(),source:None},Pending::Export);
            wait_for_worker(&mut app);
            app.dispatch(Command::ImportTarget("ui_csv_probe".into()),Pending::ImportMetadata);
            wait_for_worker(&mut app);
            assert_eq!(app.csv_mapping.schema.as_deref(),Some("rustable_test"));
            assert_eq!(app.csv_mapping.destinations,vec![Some(1),Some(0)]);
            let preview = app.csv_preview.as_ref().unwrap();
            let request = db::csv_import::Request {
                schema:app.csv_mapping.schema.clone(),source:preview.source.clone().unwrap(),
                options:preview.options,table:app.csv_mapping.table.clone(),columns:app.csv_mapping.columns.clone(),
                destinations:app.csv_mapping.destinations.clone(),empty_as_null:false,postgres_inserts:false,
            };
            let sample = crate::review_sql::readable_dialect(&request.mysql_sql().unwrap(),
                &request.values(&preview.rows[0]),app.session_dialect.unwrap());
            assert!(sample.contains("`rustable_test`.`ui_csv_probe`"));
            assert!(sample.contains("日本"));
            let review = (request,vec![sample]);
            app.csv_review = Some(review.clone());
            key(&ctx,&mut app,shortcut,egui::Modifiers {command:true,mac_cmd:true,..Default::default()});
            wait_for_worker(&mut app);
            assert!(app.error.is_none(),"{:?}",app.error);
            assert!(app.csv_review.is_none());
            assert!(app.csv_preview.is_none());
            assert_eq!(observer.query_first::<u64,_>("SELECT COUNT(*) FROM ui_csv_probe").unwrap(),Some(id));
            // Retrying the same snapshot causes a PK conflict; keep it reviewable.
            app.csv_review = Some(review);
            app.commit_csv_import();
            wait_for_worker(&mut app);
            let error = app.error.as_deref().expect("duplicate import should fail");
            assert!(error.contains("1062 (23000)"), "{error}");
            assert!(!error.contains("MySqlError"), "{error}");
            assert!(app.csv_review.is_some());
            assert_eq!(observer.query_first::<u64,_>("SELECT COUNT(*) FROM ui_csv_probe").unwrap(),Some(id));
            app.csv_review = None;
            app.error = None;
        }
        observer.query_drop("DROP TABLE ui_csv_probe").unwrap();
    }

    #[test]
    fn failed_import_retains_review_and_renders_error_above_mapping() {
        let ctx = egui::Context::default();
        let mut app = setup(&ctx);
        app.safe = false;
        // The real worker rejects this deliberately unmapped request.
        app.commit_csv_import();
        wait_for_worker(&mut app);
        assert!(
            app.error
                .as_ref()
                .unwrap()
                .contains("Choose at least one destination column")
        );
        assert!(app.csv_preview.is_some());
        assert!(app.csv_review.is_some());
        let _ = ctx.run(Default::default(), |ctx| app.csv_import_review(ctx));
        let output = ctx.run(Default::default(), |ctx| app.csv_import_review(ctx));
        fn contains(shape: &egui::Shape, needle: &str) -> bool {
            match shape {
                egui::Shape::Text(text) => text.galley.job.text.contains(needle),
                egui::Shape::Vec(shapes) => shapes.iter().any(|s| contains(s, needle)),
                _ => false,
            }
        }
        assert!(
            output
                .shapes
                .iter()
                .any(|s| contains(&s.shape, "Choose at least one destination column"))
        );
        key(&ctx, &mut app, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(app.csv_review.is_none());
        assert!(app.csv_preview.is_some());
    }
}

#[cfg(test)]
mod refresh_shortcut_tests {
    use super::*;
    #[test]
    fn activity_shortcut_does_not_consume_copy_on_windows_or_linux() {
        let ctx = egui::Context::default();
        for os in [egui::os::OperatingSystem::Windows, egui::os::OperatingSystem::Nix] {
            ctx.set_os(os);
            let shortcut = activity_shortcut_modifiers(&ctx);
            let copy = egui::Modifiers { ctrl: true, command: true, ..Default::default() };
            for alt in [false, true] {
                let modifiers = egui::Modifiers { alt, ..copy };
                let _ = ctx.run(
                    egui::RawInput {
                        events: vec![egui::Event::Key {
                            key: egui::Key::C,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers,
                        }],
                        ..Default::default()
                    },
                    |ctx| {
                        assert_eq!(
                            ctx.input_mut(|i| i.consume_key(shortcut, egui::Key::C)),
                            alt
                        );
                        if !alt {
                            assert!(ctx.input_mut(|i| {
                                i.consume_key(egui::Modifiers::COMMAND, egui::Key::C)
                            }));
                        }
                    },
                );
            }
        }
    }

    #[test]
    fn empty_table_workspace_refreshes_schema() {
        let mut app = Rustable::with_preferences(&egui::Context::default(), Preferences::default());
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while app.pending.is_some() && Instant::now() < deadline {
            app.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(app.pending.is_none());
        app.view = View::Data;
        app.browse.table.clear();
        app.refresh_current_view();
        assert!(matches!(app.pending, Some(Pending::Schema)));
        assert!(app.browse.table.is_empty());
    }

    #[test]
    fn refresh_preserves_filter_sort_and_page() {
        let mut app = Rustable::with_preferences(&egui::Context::default(), Preferences::default());
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while app.pending.is_some() && Instant::now() < deadline {
            app.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(app.pending.is_none());
        app.browse = Browse {
            filters: Vec::new(),
            table: "customers".into(),
            filter_column: Some("name".into()),
            filter: "Avery".into(),
            sort: Some(("id".into(), true)),
            offset: 500,
            limit: 0,
        };
        let browse = app.browse.clone();
        app.view = View::Data;
        app.refresh_current_view();
        assert_eq!(app.browse, browse);
        assert!(matches!(app.pending, Some(Pending::Table)));
    }
}

#[cfg(test)]
mod session_window_tests {
    use super::*;
    use crate::session_windows::{WindowConnection, WindowRequest};
    #[test]
    fn recovery_keeps_only_first_editor_including_empty_file_edits() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        let mut file = QueryTab::new(String::new());
        file.saved(PathBuf::from("/tmp/recovery-empty-file.sql"), "SELECT 1;".into());
        app.tabs = vec![file, QueryTab::new("SELECT 42;".into())];
        let documents = app.recovery_documents();
        assert_eq!(documents.len(), 1);
        assert_eq!(documents[0].saved_sql.as_deref(), Some("SELECT 1;"));
        let mut storage = Storage::default();
        let mut root = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        root.save_with_window_documents(&mut storage, documents);
        let mut prefs: Preferences = eframe::get_value(&storage, "workspace").unwrap();
        // Migrate older snapshots containing several editors for the same connection.
        prefs.window_documents.push(QueryDocument { sql: "SELECT 99;".into(), ..Default::default() });
        let restored = Rustable::with_launcher_preferences(&ctx, prefs);
        assert_eq!(restored.window_recovery.len(), 1);
        assert!(restored.window_recovery[0].sql.is_empty());
        assert!(restored.window_recovery[0].dirty);
        assert!(restored.pending.is_none());
    }

    #[test]
    fn launcher_starts_disconnected_and_preserves_legacy_documents_for_explicit_recovery() {
        let ctx = egui::Context::default();
        let fresh = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        assert!(fresh.window_recovery.is_empty());
        assert!(fresh.tabs.iter().all(|tab| tab.sql.is_empty()));
        assert!(fresh.pending.is_none());
        let mut launcher = Rustable::with_launcher_preferences(
            &ctx,
            Preferences {
                documents: vec![QueryDocument {
                    sql: "DROP TABLE customers;".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        assert!(launcher.pending.is_none());
        assert!(!launcher.has_connection());
        assert!(launcher.objects.is_empty());
        assert!(launcher.activity.is_empty());
        assert_eq!(launcher.window_recovery.len(), 1);
        assert!(launcher.connections);
        launcher.recover_next_window = true;
        launcher.window_requests.push(WindowRequest {
            title: "Demo".into(),
            recover_sql: false,
            identity: None,
            connection: WindowConnection::Demo,
        });
        let request = launcher.take_window_requests().pop().unwrap();
        assert!(request.recover_sql);
        assert!(!launcher.recover_next_window);
        let mut child = launcher.new_window(&ctx, request);
        wait(&mut child);
        assert!(launcher.window_recovery.is_empty());
        assert!(!launcher.has_connection());
        assert!(
            child
                .objects
                .iter()
                .any(|object| object.name == "customers")
        );
        assert_eq!(child.tabs[0].sql, "DROP TABLE customers;");
        assert!(child.view == View::Query);
        assert!(
            child.prefs.history.is_empty(),
            "Recovery must not run the restored SQL"
        );
        launcher.archive_window(child);
        assert_eq!(launcher.window_recovery.len(), 1);
        let mut storage = Storage::default();
        launcher.save_with_window_documents(&mut storage, Vec::new());
        let restored: Preferences = eframe::get_value(&storage, "workspace").unwrap();
        let restored = Rustable::with_launcher_preferences(&ctx, restored);
        assert_eq!(restored.window_recovery[0].sql, "DROP TABLE customers;");
        assert!(restored.pending.is_none());
    }

    #[test]
    fn command_n_requests_the_launcher_from_child_without_touching_its_session() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        app.child_window = true;
        let _ = ctx.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::N,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                }],
                ..Default::default()
            },
            |ctx| app.manager_shortcut(ctx),
        );
        assert!(app.take_manager_request());
        assert!(app.pending.is_none());
        assert!(app.window_requests.is_empty());
    }

    #[test]
    fn repeated_launcher_opens_create_distinct_sessions_for_the_same_database() {
        let ctx = egui::Context::default();
        let mut launcher = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        let file = tempfile::NamedTempFile::new().unwrap();
        for _ in 0..2 {
            launcher.window_requests.push(WindowRequest {
                title: "Repeated".into(),
                recover_sql: false,
                identity: None,
                connection: WindowConnection::Sqlite(file.path().into()),
            });
        }
        let requests = launcher.take_window_requests();
        assert_eq!(requests.len(), 2);
        let mut children: Vec<_> = requests
            .into_iter()
            .map(|request| launcher.new_window(&ctx, request))
            .collect();
        for child in &mut children {
            wait(child);
        }
        assert_ne!(children[0].tabs[0].id, children[1].tabs[0].id);
        children[0].tabs[0].sql = "SELECT 'first window';".into();
        assert!(children[1].tabs[0].sql.is_empty());
        assert!(!launcher.has_connection());
        assert!(launcher.pending.is_none());
    }
    #[derive(Default)]
    struct Storage(std::collections::HashMap<String, String>);
    impl eframe::Storage for Storage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.into(), value);
        }
        fn flush(&mut self) {}
    }
    fn wait(app: &mut Rustable) {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while app.pending.is_some() && Instant::now() < deadline {
            app.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(app.pending.is_none(), "worker did not complete");
    }
    #[test]
    fn shared_theme_favorites_and_recent_history_publish_without_resurrection() {
        let ctx = egui::Context::default();
        let mut root = Rustable::with_preferences(&ctx, Preferences::default());
        let mut child = Rustable::with_preferences(&ctx, Preferences::default());
        let mut sibling = Rustable::with_preferences(&ctx, Preferences::default());
        root.prefs.history = (0..100).map(|i| format!("old {i}")).collect();
        root.shared_preferences_dirty = true;
        assert!(root.publish_shared_preferences());
        root.sync_window_preferences(&mut child);
        child.prefs.appearance = Appearance::Dark;
        child.prefs.favorites.push("SELECT 'favorite'".into());
        child.prefs.redis_browser.tree = false;
        child.prefs.redis_browser.separator = "/".into();
        child.prefs.redis_browser.snippets.push(crate::redis_preferences::Snippet {name:"Profile".into(),command:"GET profile".into()});
        child.prefs.history.insert(0, "SELECT 'latest'".into());
        child.shared_preferences_dirty = true;
        assert!(root.merge_window_preferences(&mut child));
        root.sync_window_preferences(&mut sibling);
        assert_eq!(root.prefs.appearance, Appearance::Dark);
        assert_eq!(sibling.prefs.appearance, Appearance::Dark);
        assert_eq!(sibling.prefs.favorites, child.prefs.favorites);
        assert!(!sibling.prefs.redis_browser.tree);
        assert_eq!(sibling.prefs.redis_browser.separator, "/");
        assert_eq!(root.prefs.redis_browser.snippets[0].command, "GET profile");
        assert_eq!(root.prefs.history.len(), 100);
        assert_eq!(root.prefs.history[0], "SELECT 'latest'");
        assert!(!root.prefs.history.contains(&"old 99".into()));
        child.prefs.favorites.clear();
        child.prefs.redis_browser.snippets.clear();
        child.shared_preferences_dirty = true;
        root.merge_window_preferences(&mut child);
        // Stale sibling snapshot cannot resurrect removed favorites during save/close.
        assert!(!root.merge_window_preferences(&mut sibling));
        assert!(root.prefs.favorites.is_empty());
        root.sync_window_preferences(&mut sibling);
        assert!(sibling.prefs.favorites.is_empty());
        assert!(sibling.prefs.redis_browser.snippets.is_empty());
        let file = tempfile::NamedTempFile::new().unwrap();
        let new_child = root.new_window(
            &ctx,
            WindowRequest {
                recover_sql: false,
                identity: None,
                title: "New".into(),
                connection: WindowConnection::Sqlite(file.path().into()),
            },
        );
        assert_eq!(new_child.prefs.appearance, Appearance::Dark);
        let mut storage = Storage::default();
        root.save_with_window_documents(&mut storage, vec![]);
        let prefs: Preferences = eframe::get_value(&storage, "workspace").unwrap();
        assert_eq!(prefs.appearance, Appearance::Dark);
        assert!(prefs.favorites.is_empty());
        assert_eq!(prefs.history[0], "SELECT 'latest'");
    }
    #[test]
    fn sql_button_recovers_closed_drafts_and_creates_new_when_none_closed() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        app.tabs = vec![QueryTab::new("SELECT 1".into())];
        app.close_tab(0);
        app.open_sql();
        assert_eq!(app.tabs[app.tab].sql, "SELECT 1");
        app.open_sql();
        assert_eq!(app.tabs.len(), 2);
        app.close_tab(0);
        app.open_sql();
        assert_eq!(app.tabs[app.tab].sql, "SELECT 1");
    }

    #[test]
    fn scoped_drafts_survive_reconnect_and_storage_without_running() {
        let ctx = egui::Context::default();
        let mut root = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        let request = |id| WindowRequest {
            recover_sql: false,
            identity: Some(ProfileIdentity { id: crate::connection_profiles::ProfileId(id), name: "Test".into(), environment: "Local".into(), color: [0; 3] }),
            title: "Test".into(), connection: WindowConnection::Demo,
        };
        let mut child = root.new_window(&ctx, request(42));
        wait(&mut child);
        child.tabs = vec![QueryTab::new("SELECT 'unsent'".into()), QueryTab::new("SELECT 'second'".into())];
        let mut live_storage = Storage::default();
        root.save_with_window_documents(&mut live_storage, child.recovery_documents());
        let live_prefs = eframe::get_value(&live_storage, "workspace").unwrap();
        let mut restarted = Rustable::with_launcher_preferences(&ctx, live_prefs);
        let mut recovered = restarted.new_window(&ctx, request(42));
        wait(&mut recovered);
        recovered.open_sql();
        assert_eq!(recovered.tabs.len(), 1);
        assert_eq!(recovered.tabs[0].sql, "SELECT 'unsent'");
        root.archive_window(child);
        let mut storage = Storage::default();
        root.save_with_window_documents(&mut storage, vec![]);
        let prefs = eframe::get_value(&storage, "workspace").unwrap();
        let mut root = Rustable::with_launcher_preferences(&ctx, prefs);
        let other = root.new_window(&ctx, request(43));
        assert!(other.window_recovery.is_empty());
        let mut child = root.new_window(&ctx, request(42));
        wait(&mut child);
        assert!(!child.tabs.iter().any(|tab| tab.open));
        child.open_sql();
        assert_eq!(child.tabs.len(), 1);
        assert_eq!(child.tabs[0].sql, "SELECT 'unsent'");
        assert!(child.tabs.iter().all(|tab| tab.results.is_empty()));
    }

    #[test]
    fn windows_have_independent_connections_and_recover_drafts_without_profile_overwrite() {
        let ctx = egui::Context::default();
        let mut root = Rustable::with_preferences(&ctx, Preferences::default());
        wait(&mut root);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("child.sqlite");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE child_only(id INTEGER);")
            .unwrap();
        let mut child = root.new_window(
            &ctx,
            WindowRequest {
                recover_sql: false,
                identity: None,
                title: "Child".into(),
                connection: WindowConnection::Sqlite(path),
            },
        );
        assert!(child.close_blocked());
        wait(&mut child);
        assert!(!child.close_blocked());
        assert!(root.objects.iter().any(|object| object.name == "customers"));
        assert!(
            !root
                .objects
                .iter()
                .any(|object| object.name == "child_only")
        );
        assert!(
            child
                .objects
                .iter()
                .any(|object| object.name == "child_only")
        );
        assert!(
            !child
                .objects
                .iter()
                .any(|object| object.name == "customers")
        );
        assert_ne!(root.tabs[0].id, child.tabs[0].id);
        assert!(child.tabs.iter().all(|tab| !tab.open));
        child.tabs[0].saved("/tmp/window-query.sql".into(), "SELECT 1;".into());
        child.tabs[0].sql = "SELECT 'recover this';".into();
        child.tabs[0].refresh_dirty();
        let mut storage = Storage::default();
        root.save_with_window_documents(&mut storage, child.recovery_documents());
        assert!(root.prefs.window_documents.is_empty());
        let preferences: Preferences = eframe::get_value(&storage, "workspace").unwrap();
        assert_eq!(preferences.window_documents.len(), 1);
        assert_eq!(
            preferences.window_documents[0].saved_sql.as_deref(),
            Some("SELECT 1;")
        );
        let mut restored = Rustable::with_preferences(&ctx, preferences);
        wait(&mut restored);
        assert!(restored.window_recovery[0].dirty);
        assert_eq!(restored.window_recovery[0].sql, "SELECT 'recover this';");
        root.archive_window(child);
        assert_eq!(root.window_recovery.len(), 1);
        root.reopen_tab();
        assert!(root.window_recovery.is_empty());
        assert_eq!(root.tabs[root.tab].sql, "SELECT 'recover this';");
        assert!(root.tabs[root.tab].dirty);
    }
    #[test]
    fn child_manager_requests_are_routed_to_root_without_creating_local_profiles() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.child_window = true;
        app.connections = true;
        app.connections_window(&ctx);
        assert!(!app.connections);
        assert!(app.take_manager_request());
        assert!(!app.take_manager_request());
        assert!(app.prefs.saved_connections.profiles.is_empty());
    }
}

#[cfg(test)]
mod schema_display_tests {
    use super::*;

    fn inline_rename_app() -> Rustable {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        app.engine = "SQLite".into();
        app.safe = false;
        app.browse.table = "customers".into();
        app.objects.push(db::Object {
            name: "customers".into(),
            kind: "table".into(),
            schema: None,
            display_name: None,
            metadata_error: None,
            columns: vec![],
            ddl: String::new(),
        });
        app
    }

    #[test]
    fn inline_nullability_preserves_other_alterations_and_can_revert() {
        let mut app = inline_rename_app();
        app.columns.push(Column {
            name: "name".into(),
            data_type: "TEXT".into(),
            not_null: false,
            default: String::new(),
            pk: false,
            generated: false,
        });
        let original = Change::AlterColumn {
            table: "customers".into(),
            column: "name".into(),
            data_type: Some("VARCHAR(100)".into()),
            not_null: None,
            default: Some(Some(Value::Text("Guest".into()))),
        };
        app.changes.push(original.clone());
        app.stage_column_nullability(0, true);
        assert_eq!(app.changes.len(), 1);
        assert!(
            matches!(&app.changes[0], Change::AlterColumn { data_type: Some(t), not_null: Some(true), default: Some(Some(Value::Text(d))), .. } if t == "VARCHAR(100)" && d == "Guest")
        );
        app.stage_column_nullability(0, false);
        assert_eq!(app.changes, vec![original]);
        app.changes.clear();
        app.stage_column_nullability(0, true);
        assert_eq!(app.changes.len(), 1);
        app.stage_column_nullability(0, false);
        assert!(app.changes.is_empty());
    }

    #[test]
    fn inline_nullability_respects_safe_mode_and_protected_columns() {
        let mut app = inline_rename_app();
        app.columns.push(Column {
            name: "id".into(),
            data_type: "INTEGER".into(),
            not_null: false,
            default: String::new(),
            pk: true,
            generated: false,
        });
        app.stage_column_nullability(0, true);
        assert!(app.changes.is_empty());
        app.columns[0].pk = false;
        app.columns[0].generated = true;
        app.stage_column_nullability(0, true);
        assert!(app.changes.is_empty());
        app.columns[0].generated = false;
        app.safe = true;
        app.stage_column_nullability(0, true);
        assert!(app.changes.is_empty());
        app.safe = false;
        app.stage_column_nullability(0, true);
        assert_eq!(app.changes.len(), 1);
    }

    #[test]
    fn escape_cancels_inline_name_without_staging() {
        let ctx = egui::Context::default();
        let mut app = inline_rename_app();
        app.columns.push(Column {
            name: "name".into(),
            data_type: "TEXT".into(),
            not_null: false,
            default: String::new(),
            pk: false,
            generated: false,
        });
        app.rename_inline = true;
        app.rename_focus = true;
        app.rename = Some(("name".into(), "draft_name".into()));
        let mut frame = |events| {
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.structure(ui));
                },
            );
        };
        frame(vec![]);
        frame(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(app.rename.is_none());
        assert!(app.changes.is_empty());
    }

    #[test]
    fn inline_rename_revises_and_reverts_one_staged_action() {
        let mut app = inline_rename_app();
        for name in ["display name", "customer_name", "name"] {
            app.rename_inline = true;
            app.rename = Some(("name".into(), name.into()));
            assert!(app.finish_cell_edit()); // Save and table switches use this path too.
            assert!(app.rename.is_none());
            assert!(!app.rename_inline);
            if name == "name" {
                assert!(app.changes.is_empty());
            } else {
                assert_eq!(
                    app.changes,
                    vec![Change::RenameColumn {
                        table: "customers".into(),
                        from: "name".into(),
                        to: name.into()
                    }]
                );
            }
        }
    }

    #[test]
    fn inline_rename_preserves_invalid_drafts_and_obeys_safe_mode() {
        let mut app = inline_rename_app();
        for name in ["", "   ", "invalid\0name"] {
            app.rename_inline = true;
            app.rename = Some(("name".into(), name.into()));
            assert!(!app.finish_cell_edit());
            assert!(app.rename.is_some());
            assert!(app.changes.is_empty());
        }
        app.rename = Some(("name".into(), "valid".into()));
        app.safe = true;
        assert!(!app.finish_cell_edit());
        assert!(app.changes.is_empty());
        app.safe = false;
        assert!(app.finish_cell_edit());
        assert_eq!(app.changes.len(), 1);
    }

    #[test]
    fn clicking_column_name_selects_structure_row_on_press() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        app.columns = vec![Column {
            name: "click_column_name".into(),
            data_type: "text".into(),
            not_null: false,
            default: String::new(),
            pk: false,
            generated: false,
        }];
        let frame = |app: &mut Rustable, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 500.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.structure(ui));
                },
            )
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let position = output
            .shapes
            .iter()
            .find_map(|shape| {
                if let egui::Shape::Text(text) = &shape.shape
                    && text.galley.text() == "click_column_name"
                {
                    Some(text.pos + egui::vec2(5.0, 5.0))
                } else {
                    None
                }
            })
            .expect("Column name must be painted");
        frame(
            &mut app,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert_eq!(app.selected_column, Some(0));
        frame(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(app.selected_column, Some(0));
    }

    #[test]
    fn schema_actions_require_a_supported_table_not_a_view_or_unknown_target() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        app.browse.table = "\"public\".\"no_primary_key\"".into();
        app.objects = vec![Object {
            schema: Some("public".into()),
            display_name: Some("no_primary_key".into()),
            name: app.browse.table.clone(),
            metadata_error: None,
            columns: Vec::new(),
            kind: "table".into(),
            ddl: String::new(),
        }];
        for engine in ["SQLite", "PostgreSQL"] {
            app.engine = engine.into();
            assert!(app.supports_schema_changes());
            app.objects[0].kind = "view".into();
            assert!(!app.supports_schema_changes());
            app.objects[0].kind = "table".into();
        }
        app.engine = "Unimplemented".into();
        assert!(!app.supports_schema_changes());
        app.engine = "PostgreSQL".into();
        app.objects.clear();
        assert!(!app.supports_schema_changes());
    }

    #[test]
    fn plain_tab_name_survives_schema_catalog_switch_without_losing_identity() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        let qualified = "\"qa.schema\".\"odd\"\"table\"".to_owned();
        app.objects = vec![Object {
            schema: Some("qa.schema".into()),
            display_name: Some("odd\"table".into()),
            name: qualified.clone(),
            metadata_error: None,
            columns: Vec::new(),
            kind: "table".into(),
            ddl: String::new(),
        }];
        app.open_table(qualified.clone());
        assert_eq!(app.current_table_name(), "odd\"table");
        assert_eq!(app.browse.table, qualified);
        app.objects.clear();
        app.schemas = db::SchemaCatalog {
            selected: Some("different_schema".into()),
            names: vec!["different_schema".into()],
        };
        assert_eq!(app.current_table_name(), "odd\"table");
        assert_eq!(app.browse.table, qualified);
        app.browse.table = "a SQLite table".into();
        assert_eq!(app.current_table_name(), "a SQLite table");
    }
}

#[cfg(test)]
mod bracket_tab_navigation_tests {
    use super::*;
    fn fixture() -> (egui::Context, Rustable) {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        app.connections = false;
        app.browse.table = "table".into();
        app.table_loaded = true; // This fixture represents an already loaded table tab.
        app.view = View::Data;
        app.tabs = vec![
            QueryTab::new("SELECT 1".into()),
            QueryTab::new("closed".into()),
            QueryTab::new("SELECT 3".into()),
        ];
        app.tabs[1].open = false;
        app.tab = 0;
        (ctx, app)
    }
    #[test]
    fn wraps_rendered_order_and_skips_closed_retained_tabs() {
        let (_ctx, mut app) = fixture();
        app.navigate_workspace_tab(true);
        assert!(app.view == View::Query);
        assert_eq!(app.tab, 0);
        app.navigate_workspace_tab(true);
        assert_eq!(app.tab, 2);
        app.navigate_workspace_tab(true);
        assert!(app.view == View::Data);
        app.navigate_workspace_tab(false);
        assert!(app.view == View::Query);
        assert_eq!(app.tab, 2);
        app.navigate_workspace_tab(false);
        assert_eq!(app.tab, 0);
        app.navigate_workspace_tab(false);
        assert!(app.view == View::Data);
        assert!(!app.tabs[1].open);
        app.browse.table.clear();
        app.table_tabs.clear();
        app.view = View::Query;
        app.tab = 0;
        app.navigate_workspace_tab(false);
        assert_eq!(app.tab, 2);
        app.tabs[2].open = false;
        app.tab = 0;
        app.navigate_workspace_tab(true);
        assert_eq!(app.tab, 0);
    }
    #[test]
    fn tab_navigation_prompts_without_parsing_and_discard_resumes_switch() {
        let (_ctx, mut app) = fixture();
        app.edit = Some(CellEdit {
            bulk_rows: Vec::new(),
            bulk_changed: false, undo_initialized: false,
            insert_id: None,
            advance: 0,
            table: "table".into(),
            row: vec![Value::Integer(1)],
            original_value: Value::Integer(1),
            column: "id".into(),
            text: "not an integer".into(),
            kind: 1,
            focus: false,
            inspector: false,
        });
        app.navigate_workspace_tab(true);
        assert!(app.view == View::Data);
        assert!(app.edit.is_some());
        assert!(app.changes.is_empty());
        assert!(app.navigation_confirmation.is_some());
        assert!(app.error.is_none());
        app.resolve_navigation(false);
        app.edit.as_mut().unwrap().text = "2".into();
        app.navigate_workspace_tab(true);
        assert!(app.view == View::Data);
        app.resolve_navigation(true);
        assert!(app.view == View::Query);
        assert!(app.edit.is_none());
        assert!(app.changes.is_empty());
    }
    fn event(
        key: egui::Key,
        physical_key: Option<egui::Key>,
        pressed: bool,
        shift: bool,
    ) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers {
                command: true,
                shift,
                ..Default::default()
            },
        }
    }
    #[test]
    fn event_modifiers_physical_fallback_and_modal_ownership() {
        let (ctx, mut app) = fixture();
        let _ = ctx.run(
            egui::RawInput {
                events: vec![
                    event(egui::Key::CloseBracket, None, true, true),
                    event(egui::Key::CloseBracket, None, false, true),
                ],
                ..Default::default()
            },
            |ctx| app.workspace_tab_shortcuts(ctx),
        );
        assert!(app.view == View::Query);
        assert_eq!(app.tab, 0);
        let _ = ctx.run(
            egui::RawInput {
                events: vec![event(
                    egui::Key::Num0,
                    Some(egui::Key::CloseBracket),
                    true,
                    true,
                )],
                ..Default::default()
            },
            |ctx| app.workspace_tab_shortcuts(ctx),
        );
        assert_eq!(app.tab, 2);
        let _ = ctx.run(
            egui::RawInput {
                events: vec![event(egui::Key::OpenBracket, None, true, false)],
                ..Default::default()
            },
            |ctx| app.workspace_tab_shortcuts(ctx),
        );
        assert_eq!(app.tab, 2);
        app.review = Some(ChangePlan::default());
        let _ = ctx.run(
            egui::RawInput {
                events: vec![event(egui::Key::OpenBracket, None, true, true)],
                ..Default::default()
            },
            |ctx| app.workspace_tab_shortcuts(ctx),
        );
        assert_eq!(app.tab, 2);
        app.review = None;
        app.connections = true;
        let _ = ctx.run(
            egui::RawInput {
                events: vec![event(egui::Key::OpenBracket, None, true, true)],
                ..Default::default()
            },
            |ctx| app.workspace_tab_shortcuts(ctx),
        );
        assert_eq!(app.tab, 2);
    }
}

#[cfg(test)]
mod result_pin_tests {
    use super::*;
    fn wait(app: &mut Rustable) {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while app.pending.is_some() {
            assert!(Instant::now() < deadline, "worker timed out");
            app.poll();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    #[test]
    fn pagination_preserves_page_and_rows_when_edit_is_invalid() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        wait(&mut app);
        app.view = View::Data;
        app.browse.table = "customers".into();
        app.browse.offset = db::PAGE_SIZE;
        app.table = Arc::new(Grid {
            columns: vec!["id".into()],
            rows: vec![vec![Value::Integer(1)]; db::PAGE_SIZE],
            truncated: true, ..Default::default()
        });
        app.edit = Some(CellEdit {
            bulk_rows: Vec::new(), bulk_changed: false, undo_initialized: false, insert_id: None, advance: 0,
            table: "customers".into(), row: vec![Value::Integer(1)],
            original_value: Value::Integer(1), column: "id".into(),
            text: "invalid".into(), kind: 1, focus: false, inspector: false,
        });
        let grid = app.table.clone();
        for next in [true, false] {
            app.change_table_page(next);
            assert_eq!(app.browse.offset, db::PAGE_SIZE);
            assert!(Arc::ptr_eq(&grid, &app.table));
            assert!(app.pending.is_none());
            assert_eq!(app.edit.as_ref().unwrap().text, "invalid");
        }
        app.edit = None;
        app.browse.offset = usize::MAX;
        app.change_table_page(true);
        assert_eq!(app.browse.offset, usize::MAX);
        assert!(app.pending.is_none());
        app.browse.offset = db::PAGE_SIZE;
        app.change_table_page(false);
        assert_eq!(app.browse.offset, 0);
        assert!(matches!(app.pending, Some(Pending::Table)));
        wait(&mut app);
        app.change_table_page(false);
        assert!(app.pending.is_none(), "previous at the first page is a no-op");
    }
    #[test]
    fn removing_last_filter_clears_results_and_closes_filter_bar() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        wait(&mut app);
        app.browse.table = "customers".into();
        let rule = db::filters::Filter::new("name".into());
        app.browse.filters = vec![rule.clone()];
        app.filter_rules = vec![rule.clone()];
        app.filter_rules_original = vec![Some(rule)];
        app.filters_visible = true;
        app.browse.offset = 500;
        app.remove_filter_rule(0);
        assert!(app.browse.filters.is_empty());
        assert!(app.filter_rules.is_empty());
        assert!(app.filter_rules_original.is_empty());
        assert!(!app.filters_visible);
        assert_eq!(app.browse.offset, 0);
        assert!(matches!(app.pending, Some(Pending::Table)));
        wait(&mut app);
    }

    #[test]
    fn workspace_pane_preferences_survive_merge_and_serialization() {
        let ctx = egui::Context::default();
        let mut root = Rustable::with_preferences(&ctx, Preferences::default());
        let mut child = Rustable::with_preferences(&ctx, Preferences::default());
        child.prefs.activity_visible = true;
        child.prefs.pane_sizes.activity = Some(245.0);
        child.prefs.pane_sizes.query_editor = Some(330.0);
        child.shared_preferences_dirty = true;
        assert!(root.merge_window_preferences(&mut child));
        let restored: Preferences = serde_json::from_str(&serde_json::to_string(&root.prefs).unwrap()).unwrap();
        assert!(restored.activity_visible);
        assert_eq!(restored.pane_sizes.activity, Some(245.0));
        assert_eq!(restored.pane_sizes.query_editor, Some(330.0));
        let mut sibling = Rustable::with_preferences(&ctx, Preferences::default());
        root.sync_window_preferences(&mut sibling);
        assert!(sibling.prefs.activity_visible);
        assert_eq!(sibling.prefs.pane_sizes.query_editor, Some(330.0));
    }

    #[test]
    fn invalid_cell_draft_blocks_filter_apply_and_clear_atomically() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        wait(&mut app);
        app.browse.table = "customers".into();
        app.browse.offset = 500;
        app.browse.filter_column = Some("name".into());
        app.browse.filter = "applied".into();
        app.filter_column = "email".into();
        app.filter = "draft filter".into();
        app.edit = Some(CellEdit {
            bulk_rows: Vec::new(), bulk_changed: false, undo_initialized: false, insert_id: None, advance: 0,
            table: "customers".into(), row: vec![Value::Integer(1)],
            original_value: Value::Integer(1), column: "id".into(),
            text: "not an integer".into(), kind: 1, focus: false, inspector: false,
        });
        let grid = app.table.clone();
        for clear in [false, true] {
            app.apply_filter_rules(if clear { Vec::new() } else { vec![db::filters::Filter::new("email".into())] });
            assert_eq!(app.browse.offset, 500);
            assert_eq!(app.browse.filter_column.as_deref(), Some("name"));
            assert_eq!(app.browse.filter, "applied");
            assert_eq!(app.filter, "draft filter");
            assert!(Arc::ptr_eq(&grid, &app.table));
            assert!(app.pending.is_none());
            assert_eq!(app.edit.as_ref().unwrap().text, "not an integer");
            assert!(app.error.is_some());
        }
        // Resolving the draft permits the same Clear action to reset all
        // applied filter state and dispatch a new first page.
        app.edit = None;
        app.apply_filter_rules(Vec::new());
        assert_eq!(app.browse.offset, 0);
        assert!(app.browse.filter_column.is_none());
        assert!(app.browse.filter.is_empty());
        assert!(matches!(app.pending, Some(Pending::Table)));
        wait(&mut app);
    }
    #[test]
    fn table_find_focuses_filter_without_changing_applied_filter() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        wait(&mut app);
        app.view = View::Data;
        app.browse.filter_column = Some("name".into());
        app.browse.filter = "applied".into();
        app.filter = "draft".into();
        let frame = |app: &mut Rustable| {
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
                events: vec![egui::Event::Key {
                    key: egui::Key::F, physical_key: None, pressed: true,
                    repeat: false, modifiers: egui::Modifiers::COMMAND,
                }],
                ..Default::default()
            }, |ctx| { app.workspace_shortcuts(ctx); app.workspace(ctx); });
        };
        // A dialog owns Cmd+F even on its first frame.
        app.history = true;
        frame(&mut app);
        assert!(!app.filters_visible);
        app.history = false;
        frame(&mut app);
        assert!(app.filters_visible);
        assert!(ctx.memory(|m| m.has_focus(egui::Id::new("table-filter-value"))));
        assert_eq!(app.filter, "draft");
        assert_eq!(app.browse.filter, "applied");
        assert_eq!(app.browse.filter_column.as_deref(), Some("name"));
        assert!(app.pending.is_none());
        assert!(!app.tabs[0].search.open);
        assert!(!app.tabs[0].result_search.open);
    }
    #[test]
    fn below_grid_clears_and_row_tails_select_with_select_all_available() {
        for query in [false, true] {
            for pos in [egui::pos2(200.0, 250.0), egui::pos2(580.0, 50.0)] {
                let ctx = egui::Context::default();
                let mut app = Rustable::with_optional_connection(&ctx, Preferences::default(), None, None);
                app.connections = false;
                app.view = if query { View::Query } else { View::Data };
                app.tabs[0].focus_editor = false;
                let grid = Arc::new(Grid {
                    columns: vec!["id".into(), "name".into()],
                    rows: (0..3).map(|n| vec![Value::Integer(n), Value::Text(format!("Item {n}"))]).collect(),
                    ..Default::default()
                });
                app.table = grid.clone();
                app.tabs[0].grid = grid;
                let frame = |app: &mut Rustable, events| {
                    ctx.run(egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0))),
                        events, ..Default::default()
                    }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui)); })
                };
                frame(&mut app, vec![]);
                app.selected = app.row_selection.click(1, false, false, None);
                app.row_selection.cell_columns = Some((1, 1));
                for pressed in [true, false] {
                    frame(&mut app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                        pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                    }]);
                }
                if pos.y < 100.0 {
                    assert_eq!(app.selected, Some(0), "row tail selects its row, query={query}");
                    assert_eq!(app.row_selection.rows.iter().copied().collect::<Vec<_>>(), vec![0]);
                } else {
                    assert_eq!(app.selected, None, "space below rows clears, query={query}");
                    assert!(app.row_selection.rows.is_empty());
                }
                assert_eq!(app.row_selection.cell_columns, None);
                frame(&mut app, vec![egui::Event::Key {
                    key: egui::Key::A, physical_key: None, pressed: true, repeat: false,
                    modifiers: egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND,
                }]);
                assert_eq!(app.row_selection.rows.len(), 3);
                assert_eq!(app.row_selection.cell_columns, None, "Select All includes every column");
            }
        }
    }

    #[test]
    fn main_table_select_all_without_prior_cell_focus() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_optional_connection(&ctx, Preferences::default(), None, None);
        app.connections = false;
        app.view = View::Data;
        app.table = Arc::new(Grid {
            columns: vec!["id".into()],
            rows: (0..3).map(|n| vec![Value::Integer(n)]).collect(),
            ..Default::default()
        });
        let frame = |app: &mut Rustable, events| {
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0))),
                events, ..Default::default()
            }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui)); });
        };
        frame(&mut app, vec![]);
        assert!(ctx.memory(|m| m.focused().is_none()));
        frame(&mut app, vec![egui::Event::Key {
            key: egui::Key::A, physical_key: None, pressed: true, repeat: false,
            modifiers: egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND,
        }]);
        assert_eq!(app.row_selection.rows.len(), 3);
        app.row_selection.clear();
        app.selected = None;
        let field = egui::Id::new("selection-test-filter");
        let mut text = String::from("filter text");
        for key in [false, true] {
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0))),
                events: if key { vec![egui::Event::Key {
                    key: egui::Key::A, physical_key: None, pressed: true, repeat: false,
                    modifiers: egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND,
                }] } else { vec![] },
                ..Default::default()
            }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| {
                let response = ui.add(TextEdit::singleline(&mut text).id(field));
                if !key { response.request_focus(); }
                app.data_grid(ui);
            }); });
        }
        assert!(app.row_selection.rows.is_empty(), "focused text field owns Cmd+A");
        let state = TextEdit::load_state(&ctx, field).unwrap();
        assert_eq!(state.cursor.char_range().unwrap().as_sorted_char_range(), 0..text.len());
    }

    #[test]
    fn find_shortcuts_follow_result_grid_and_search_focus() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        wait(&mut app);
        app.show_query();
        app.tabs[0].focus_editor = false;
        app.tabs[0].grid = Arc::new(Grid {
            columns: vec!["answer".into()], rows: vec![vec![Value::Integer(42)]],
            ..Default::default()
        });
        app.tabs[0].results = vec![app.tabs[0].grid.clone()];
        let frame = |app: &mut Rustable, key: Option<(egui::Key, egui::Modifiers)>| {
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
                events: key.map(|(key, modifiers)| egui::Event::Key {
                    key, physical_key: None, pressed: true, repeat: false, modifiers,
                }).into_iter().collect(),
                ..Default::default()
            }, |ctx| { app.workspace_shortcuts(ctx); app.workspace(ctx); });
        };
        frame(&mut app, None);
        let grid_id = app.tabs[0].result_grid_focus.expect("result grid rendered");
        ctx.memory_mut(|m| m.request_focus(grid_id));
        frame(&mut app, Some((egui::Key::F, egui::Modifiers::COMMAND)));
        assert!(app.tabs[0].result_search.open);
        assert!(app.tabs[0].result_search.has_focus(&ctx));
        assert!(!app.tabs[0].search.open);
        frame(&mut app, Some((egui::Key::G, egui::Modifiers::COMMAND)));
        assert!(app.tabs[0].search.action.is_none());
        frame(&mut app, Some((egui::Key::Escape, egui::Modifiers::NONE)));
        assert!(!app.tabs[0].result_search.open);
        assert!(ctx.memory(|m| m.has_focus(grid_id)));
        app.tabs[0].focus_editor = true;
        frame(&mut app, None);
        frame(&mut app, Some((egui::Key::F, egui::Modifiers::COMMAND)));
        assert!(app.tabs[0].search.open);
        assert!(!app.tabs[0].result_search.open);
    }
    #[test]
    fn pinned_result_survives_success_failure_and_releases_on_close() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        wait(&mut app);
        app.show_query();
        app.tabs[0].sql = "SELECT 42 AS answer;".into();
        app.run_query(true);
        wait(&mut app);
        let original = app.tabs[0].grid.clone();
        let weak = Arc::downgrade(&original);
        app.toggle_result_pin();
        assert_eq!(app.tabs[0].pins.items.len(), 1);
        app.tabs[0].sql = "SELECT 99 AS answer;".into();
        app.run_query(true);
        wait(&mut app);
        assert_eq!(app.tabs[0].grid.rows[0][0], Value::Integer(99));
        assert!(Arc::ptr_eq(&app.tabs[0].pins.items[0].grid, &original));
        app.tabs[0].sql = "SELECT missing_column FROM missing_table;".into();
        app.run_query(true);
        wait(&mut app);
        assert!(app.tabs[0].result_error.is_some());
        assert_eq!(app.tabs[0].pins.items[0].grid.rows[0][0], Value::Integer(42));
        // Viewing an older snapshot must not claim the latest query failed.
        app.tabs[0].selected_pin = Some(0);
        app.tabs[0].grid = original.clone();
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.query_result_message(ui));
        });
        fn has(shape: &egui::Shape, needle: &str) -> bool {
            match shape { egui::Shape::Text(text) => text.galley.text().contains(needle), egui::Shape::Vec(shapes) => shapes.iter().any(|s| has(s, needle)), _ => false }
        }
        assert!(output.shapes.iter().any(|s| has(&s.shape,"Statement 1 completed")));
        assert!(!output.shapes.iter().any(|s| has(&s.shape,"missing_table")));
        drop(original);
        app.close_tab(0);
        assert!(weak.upgrade().is_none(), "closing last editor retained snapshot");
        assert!(app.tabs[0].pins.items.is_empty());
    }
    #[test]
    fn removing_pin_updates_selection_and_persistence_excludes_results() {
        let mut tab = QueryTab::new("SELECT 1".into());
        let current = Arc::new(Grid::default());
        tab.results = vec![current.clone()];
        tab.pins.add(Arc::default(), 0).unwrap();
        tab.pins.add(Arc::default(), 1).unwrap();
        tab.selected_pin = Some(1);
        tab.grid = tab.pins.items[1].grid.clone();
        let pinned = tab.grid.clone();
        tab.remove_pin(0);
        assert_eq!(tab.selected_pin, Some(0));
        assert!(Arc::ptr_eq(&tab.grid, &pinned));
        let restored = QueryDocument::capture(&tab).restore();
        assert!(restored.pins.items.is_empty());
        assert!(restored.grid.rows.is_empty());
        tab.remove_pin(0);
        assert!(tab.selected_pin.is_none());
        assert!(Arc::ptr_eq(&tab.grid, &current));
    }
}

#[cfg(test)]
mod dialog_shortcut_tests {
    use super::*;
    fn key(ctx: &egui::Context, app: &mut Rustable, key: egui::Key, modifiers: egui::Modifiers) {
        let _ = ctx.run(egui::RawInput {
            events: vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }],
            ..Default::default()
        }, |ctx| app.workspace_shortcuts(ctx));
    }
    #[test]
    fn dialogs_block_workspace_commands_on_their_first_frame() {
        for dialog in 0..4 {
            let ctx = egui::Context::default();
            let mut app = Rustable::with_preferences(&ctx, Preferences::default());
            app.pending = None;
            app.connections = false;
            app.show_query();
            app.tabs[0].sql = "SELECT 123;".into();
            app.prefs.history.clear();
            app.error = None;
            match dialog {
                0 => app.review = Some(ChangePlan::default()),
                1 => app.history = true,
                2 => {
                    app.rename = Some(("old".into(), "new".into()));
                    app.rename_inline = false;
                }
                _ => {
                    app.add_column = Some(ColumnDraft {
                        table: "customers".into(),
                        name: "test".into(),
                        data_type: "TEXT".into(),
                        not_null: false,
                        default_kind: 0,
                        default_text: String::new(),
                        error: None,
                    })
                }
            }
            let count = app.tabs.len();
            for (key_code, modifiers) in [
                (egui::Key::R, egui::Modifiers::COMMAND),
                (egui::Key::T, egui::Modifiers::COMMAND),
                (egui::Key::W, egui::Modifiers::COMMAND),
                (egui::Key::Enter, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT),
                (egui::Key::Backspace, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT),
                (egui::Key::F, egui::Modifiers::COMMAND),
            ] {
                key(&ctx, &mut app, key_code, modifiers);
                assert!(app.pending.is_none(), "dialog {dialog}, key {key_code:?}");
                assert_eq!(app.tabs.len(), count);
                assert!(app.tabs[0].open);
                assert!(!app.tabs[0].search.open);
                assert!(app.prefs.history.is_empty());
                assert!(app.error.is_none());
            }
        }
    }
    #[test]
    fn review_disables_editor_input_and_beautify_on_first_frame() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.connections = false;
        app.show_query();
        app.tabs[0].sql = "select 1;".into();
        let frame = |app: &mut Rustable, events| {
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
                events, ..Default::default()
            }, |ctx| { app.workspace_shortcuts(ctx); app.workspace(ctx); });
        };
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        app.review = Some(ChangePlan::default());
        frame(&mut app, vec![egui::Event::Text("should not appear".into()),
            egui::Event::Key { key: egui::Key::I, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND }]);
        assert_eq!(app.tabs[0].sql, "select 1;");
        assert!(!app.tabs[0].formatter.busy());
        assert!(app.pending.is_none());
    }
    #[test]
    fn review_escape_retains_changes_and_confirmation_keeps_safe_mode_guard() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_preferences(&ctx, Preferences::default());
        app.pending = None;
        app.connections = false;
        app.safe = true;
        app.changes.push(Change::Cell { original_columns: None, table: "customers".into(), original: vec![Value::Integer(1)], column: "name".into(), value: Value::Text("pending".into()) });
        app.review = Some(ChangePlan::default());
        key(&ctx, &mut app, egui::Key::Enter, egui::Modifiers::COMMAND);
        assert!(app.error.as_deref().unwrap().contains("Safe mode"));
        assert!(app.pending.is_none());
        assert!(app.review.is_some());
        key(&ctx, &mut app, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(app.review.is_none());
        assert_eq!(app.changes.len(), 1);
    }
}

#[cfg(test)]
mod transaction_window_tests {
    use super::*;


    #[test]
    #[ignore = "requires opt-in disposable local PostgreSQL QA fixture"]
    fn disconnected_transaction_allows_recovery_without_claiming_commit_or_rollback() {
        assert_eq!(std::env::var("RUSTABLE_POSTGRES_QA").as_deref(), Ok("1"));
        let ctx = egui::Context::default();
        let config = crate::connection::PostgresConfig {
            host: "127.0.0.1".into(), port: 54329, database: "rustable_qa".into(),
            password: "rustable_qa_only".into(), tls: crate::connection::PostgresTlsMode::Disable, ..Default::default()
        };
        let mut observer = ::postgres::Client::connect(
            "host=127.0.0.1 port=54329 dbname=rustable_qa user=postgres password=rustable_qa_only",
            ::postgres::NoTls).unwrap();
        fn settle(app: &mut Rustable) {
            let deadline = Instant::now() + std::time::Duration::from_secs(5);
            while app.pending.is_some() {
                assert!(Instant::now() < deadline, "worker timeout");
                app.poll();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(),
            Command::OpenPostgres(config.clone()), None);
        settle(&mut app);
        for start in ["BEGIN; SELECT pg_backend_pid();", "SELECT pg_backend_pid();"] {
            app.dispatch(Command::Query { sql: start.into(), safe: false }, Pending::Query(0));
            settle(&mut app);
            assert!(app.tabs[0].result_error.is_none(), "{:?}", app.tabs[0].result_error);
            let Value::Integer(pid) = app.tabs[0].results.last().unwrap().rows[0][0] else { panic!("expected backend PID") };
            let killed: bool = observer.query_one("SELECT pg_terminate_backend($1)", &[&(pid as i32)])
                .unwrap().get(0);
            assert!(killed);
            app.dispatch(Command::Query { sql: "SELECT 1".into(), safe: false }, Pending::Query(0));
            settle(&mut app);
            assert!(app.tabs[0].result_error.is_some());
            assert_eq!(app.worker.transaction_state(), db::TransactionState::Disconnected);
            assert!(app.worker.transaction_state().label().contains("VERIFY WRITES"));
            assert!(!app.close_blocked(), "a dead connection cannot accept ROLLBACK");
            // Local pending edits still prevent replacement, even on a dead socket.
            app.changes.push(Change::Cell { original_columns: None, table: "t".into(), original: vec![Value::Integer(1)],
                column: "id".into(), value: Value::Integer(2) });
            assert!(app.close_blocked());
            app.dispatch(Command::OpenPostgres(config.clone()), Pending::Connect(None));
            assert!(app.pending.is_none());
            app.changes.clear();
            app.dispatch(Command::OpenPostgres(config.clone()), Pending::Connect(None));
            settle(&mut app);
            assert_eq!(app.worker.transaction_state(), db::TransactionState::Idle);
            assert_eq!(app.engine, "PostgreSQL");
        }
    }

    #[test]
    fn sqlite_transaction_survives_runs_errors_and_cancel_until_explicit_finish() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let observer = rusqlite::Connection::open(file.path()).unwrap();
        observer.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY)").unwrap();
        let ctx = egui::Context::default();
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(),
            Command::Open(Some(file.path().into())), None);
        fn settle(app: &mut Rustable) {
            let deadline = Instant::now() + std::time::Duration::from_secs(5);
            while app.pending.is_some() {
                assert!(Instant::now() < deadline, "worker timeout");
                app.poll();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        fn run(app: &mut Rustable, sql: &str, safe: bool) {
            app.dispatch(Command::Query { sql: sql.into(), safe }, Pending::Query(0));
            settle(app);
        }
        let count = || {
            observer
                .query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        settle(&mut app);
        run(&mut app, "BEGIN", false);
        run(&mut app, "INSERT INTO t VALUES(1)", false);
        assert_eq!(app.worker.transaction_state(), db::TransactionState::Active);
        assert!(app.close_blocked());
        assert_eq!(count(), 0, "other connections cannot see pending inserts");
        run(&mut app, "INSERT INTO t VALUES(1)", false);
        assert!(app.error.as_deref().unwrap().contains("transaction remains open"));
        assert_eq!(app.worker.transaction_state(), db::TransactionState::Active);
        app.worker.send(Command::Apply(db::ChangePlan::default())).unwrap();
        let error = app.worker.rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().err().unwrap();
        assert!(error.contains("COMMIT or ROLLBACK"));
        let destination = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(destination.path(), "keep").unwrap();
        app.worker.send(Command::ExportTable { path: destination.path().into(),
            browse: db::Browse { table: "t".into(), ..Default::default() }, format: db::ExportFormat::Csv }).unwrap();
        let error = app.worker.rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().err().unwrap();
        assert!(error.contains("COMMIT or ROLLBACK"));
        assert_eq!(std::fs::read_to_string(destination.path()).unwrap(), "keep");
        let csv = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(csv.path(), "id\n9\n").unwrap();
        let preview = db::csv_preview::load(csv.path(), Default::default(), None,
            &std::sync::atomic::AtomicBool::new(false)).unwrap();
        app.worker.send(Command::ImportCsv { request: db::csv_import::Request {
            schema: None,
            source: preview.source.unwrap(), options: preview.options, table: "t".into(),
            columns: vec![], destinations: vec![], empty_as_null: false, postgres_inserts: false,
        }, safe: false }).unwrap();
        let error = app.worker.rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().err().unwrap();
        assert!(error.contains("COMMIT or ROLLBACK"));
        app.dispatch(Command::Open(None), Pending::Connect(None));
        assert!(app.pending.is_none());
        assert_eq!(app.worker.transaction_state(), db::TransactionState::Active);
        app.dispatch(Command::Query {
            sql: "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n) SELECT sum(x) FROM n".into(), safe: true,
        }, Pending::Query(0));
        app.worker.cancel();
        settle(&mut app);
        assert_eq!(app.worker.transaction_state(), db::TransactionState::Active);
        run(&mut app, "ROLLBACK", true);
        assert_eq!(app.worker.transaction_state(), db::TransactionState::Idle);
        assert!(!app.close_blocked());
        assert_eq!(count(), 0);
        run(&mut app, "BEGIN", false);
        run(&mut app, "INSERT INTO t VALUES(2)", false);
        assert_eq!(count(), 0);
        run(&mut app, "COMMIT", true);
        assert_eq!(app.worker.transaction_state(), db::TransactionState::Idle);
        assert!(!app.close_blocked());
        assert_eq!(count(), 1);
        run(&mut app, "BEGIN; INSERT INTO t VALUES(3)", false);
        run(&mut app, "INSERT OR ROLLBACK INTO t VALUES(2)", false);
        assert_eq!(app.worker.transaction_state(), db::TransactionState::Idle,
            "engine-driven rollback must be reflected accurately");
        assert_eq!(count(), 1);
        run(&mut app, "SAVEPOINT edit_scope", false);
        run(&mut app, "INSERT INTO t VALUES(4)", false);
        run(&mut app, "ROLLBACK TO edit_scope", true);
        assert_eq!(app.worker.transaction_state(), db::TransactionState::Active);
        run(&mut app, "RELEASE edit_scope", true);
        assert_eq!(app.worker.transaction_state(), db::TransactionState::Idle);
        assert_eq!(count(), 1);
    }

    #[test]
    #[ignore = "requires opt-in disposable local PostgreSQL QA fixture"]
    fn open_sql_transaction_blocks_close_and_connection_replacement_until_recovery() {
        assert_eq!(std::env::var("RUSTABLE_POSTGRES_QA").as_deref(), Ok("1"));
        let ctx = egui::Context::default();
        let config = crate::connection::PostgresConfig {
            host: "127.0.0.1".into(), port: 54329, database: "rustable_qa".into(),
            password: "rustable_qa_only".into(), tls: crate::connection::PostgresTlsMode::Disable, ..Default::default()
        };
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(),
            Command::OpenPostgres(config), None);
        fn settle(app: &mut Rustable) {
            let deadline = Instant::now() + std::time::Duration::from_secs(5);
            while app.pending.is_some() {
                assert!(Instant::now() < deadline, "worker timeout");
                app.poll();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        settle(&mut app);
        assert_eq!(app.engine, "PostgreSQL");
        assert!(!app.close_blocked());
        for (sql, expected) in [
            ("BEGIN", db::TransactionState::Active),
            ("SELECT 1/0", db::TransactionState::Failed),
        ] {
            app.dispatch(Command::Query { sql: sql.into(), safe: false }, Pending::Query(0));
            settle(&mut app);
            assert_eq!(app.worker.transaction_state(), expected);
            assert!(app.close_blocked());
            assert!(expected.label().contains("TRANSACTION"));
            app.dispatch(Command::Open(None), Pending::Connect(None));
            assert!(app.pending.is_none());
            assert!(app.error.as_deref().unwrap().contains("COMMIT or ROLLBACK"));
            // Enforce the same rule on the owner thread, even if a caller bypasses UI guards.
            app.worker.send(Command::Open(None)).unwrap();
            let error = app.worker.rx.recv_timeout(std::time::Duration::from_secs(5))
                .unwrap().err().expect("replacement rejected");
            assert!(error.contains("COMMIT or ROLLBACK"));
            assert_eq!(app.worker.transaction_state(), expected);
        }
        app.dispatch(Command::Query { sql: "ROLLBACK".into(), safe: true }, Pending::Query(0));
        settle(&mut app);
        assert_eq!(app.worker.transaction_state(), db::TransactionState::Idle);
        assert!(!app.close_blocked());
        for (sql, expected) in [("BEGIN", db::TransactionState::Active), ("COMMIT", db::TransactionState::Idle)] {
            app.dispatch(Command::Query { sql: sql.into(), safe: sql == "COMMIT" }, Pending::Query(0));
            settle(&mut app);
            assert_eq!(app.worker.transaction_state(), expected);
            assert_eq!(app.close_blocked(), expected != db::TransactionState::Idle);
        }
        app.dispatch(Command::Open(None), Pending::Connect(None));
        settle(&mut app);
        assert_eq!(app.engine, "SQLite");
    }
}

#[cfg(test)]
mod mysql_editor_mode_tests {
    use super::*;
    #[test]
    #[ignore = "requires disposable MySQL/MariaDB fixture"]
    fn live_mysql_grid_edit_review_save_and_conflict() {
        use ::mysql::prelude::Queryable;
        fn settle(app: &mut Rustable) {
            let deadline = Instant::now() + std::time::Duration::from_secs(5);
            while app.pending.is_some() {
                assert!(Instant::now() < deadline, "worker timeout");
                app.poll();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        fn edit_label(app: &mut Rustable, text: &str) {
            let row = app.table.rows[0].clone();
            app.edit = Some(CellEdit {
                bulk_rows: Vec::new(), bulk_changed: false, undo_initialized: false, insert_id: None, advance: 0,
                table: app.browse.table.clone(), original_value: row[1].clone(), row,
                column: "label".into(), text: text.into(), kind: 3, focus: false, inspector: false,
            });
            assert!(app.finish_cell_edit());
        }
        let port = std::env::var("RUSTABLE_MYSQL_TEST_PORT").unwrap().parse().unwrap();
        assert!([43316, 43317].contains(&port));
        let config = crate::connection::MysqlConfig {
            host: "127.0.0.1".into(), port, user: "rustable".into(),
            password: "rustable-test-only".into(), database: "rustable_test".into(),
            tls: false, ..Default::default()
        };
        let mut observer = ::mysql::Conn::new(::mysql::OptsBuilder::default()
            .ip_or_hostname(Some("127.0.0.1")).tcp_port(port).user(Some("rustable"))
            .pass(Some("rustable-test-only")).db_name(Some("rustable_test"))).unwrap();
        observer.query_drop("DROP TABLE IF EXISTS ui_edit_probe").unwrap();
        observer.query_drop("CREATE TABLE ui_edit_probe(id INT PRIMARY KEY, label VARCHAR(40)) ENGINE=InnoDB").unwrap();
        observer.query_drop("INSERT INTO ui_edit_probe VALUES(1,'before')").unwrap();
        let ctx = egui::Context::default();
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(), Command::OpenMysql(config), None);
        settle(&mut app);
        app.safe = false;
        app.open_table("ui_edit_probe".into());
        settle(&mut app);
        assert!(app.error.is_none(), "{:?}", app.error);
        assert!(app.supports_data_changes());
        edit_label(&mut app, "日本 🦀");
        app.preview_changes();
        settle(&mut app);
        assert!(app.protection.modal_open(), "{:?}", app.error);
        assert!(app.review_sql.join("\n").contains("日本 🦀"));
        assert_eq!(observer.query_first::<String,_>("SELECT label FROM ui_edit_probe").unwrap().as_deref(), Some("before"));
        app.confirm_changes_for_test();
        settle(&mut app);
        assert!(app.error.is_none(), "{:?}", app.error);
        assert!(app.review.is_none());
        assert!(app.changes.is_empty());
        assert_eq!(app.table.rows[0][1], Value::Text("日本 🦀".into()));
        edit_label(&mut app, "local edit");
        app.preview_changes();
        settle(&mut app);
        assert!(app.protection.modal_open());
        observer.query_drop("UPDATE ui_edit_probe SET label='external edit'").unwrap();
        app.confirm_changes_for_test();
        settle(&mut app);
        assert!(app.error.is_some());
        assert!(!app.protection.modal_open());
        assert_eq!(app.changes.len(), 1);
        assert_eq!(observer.query_first::<String,_>("SELECT label FROM ui_edit_probe").unwrap().as_deref(), Some("external edit"));
        assert_eq!(app.worker.transaction_state(), db::TransactionState::Idle);
        observer.query_drop("DROP TABLE ui_edit_probe").unwrap();
    }

    #[test]
    fn stopped_worker_clears_pending_operation() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_optional_connection(&ctx, Preferences::default(), None, None);
        let (sender, receiver) = std::sync::mpsc::channel();
        app.worker.rx = receiver;
        drop(sender);
        app.pending = Some(Pending::Table);
        app.poll();
        assert!(app.pending.is_none());
        assert_eq!(app.status, "Operation failed");
        assert!(app.error.as_ref().unwrap().contains("outcome is unknown"));
        app.poll();
        assert!(app.pending.is_none());
    }

    #[test]
    fn query_error_highlight_maps_selected_text_and_clears_on_edit() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_optional_connection(&ctx, Preferences::default(), None, None);
        app.connections = false;
        app.show_query();
        let source = "SELECT '😀';\n  SELECT * FRM missing;";
        app.tabs[0].sql = source.into();
        let start = source.find("  SELECT").unwrap();
        let char_start = source[..start].chars().count();
        app.tabs[0].cursor = char_start..source.chars().count();
        let (sender, receiver) = std::sync::mpsc::channel();
        app.worker.rx = receiver;
        app.run_query(false);
        assert!(app.tabs[0].error_highlight.is_none(), "typing never marks errors");
        app.pending = Some(Pending::Query(0)); // Pair the injected reply with its editor tab.
        sender.send(Ok(Payload::Query {
            dialect: crate::sql::Dialect::Sqlite,
            report: db::ScriptResult { error: Some("syntax error".into()), error_offset: Some(9), ..Default::default() },
            objects: None, schemas: Default::default(),
        })).unwrap();
        app.poll();
        let range = app.tabs[0].error_highlight.clone().expect("failed run highlights reported token");
        assert_eq!(source.chars().skip(range.start).take(range.len()).collect::<String>(), "FRM");
        app.tabs[0].sql.push(' ');
        app.tabs[0].refresh_dirty();
        assert!(app.tabs[0].error_highlight.is_none());
        assert!(app.tabs[0].result_error.is_some(), "execution message remains available");
        app.run_query(true);
        app.tabs[0].sql.push(' ');
        app.tabs[0].refresh_dirty();
        app.pending = Some(Pending::Query(0)); // Pair the injected reply with its editor tab.
        sender.send(Ok(Payload::Query {
            dialect: crate::sql::Dialect::Sqlite,
            report: db::ScriptResult { error: Some("late error".into()), error_offset: Some(0), ..Default::default() },
            objects: None, schemas: Default::default(),
        })).unwrap();
        app.poll();
        assert!(app.tabs[0].error_highlight.is_none(), "late errors must not highlight edited SQL");
        app.run_query(true);
        app.pending = Some(Pending::Query(0)); // Pair the injected reply with its editor tab.
        sender.send(Ok(Payload::Query {
            dialect: crate::sql::Dialect::Sqlite, report: Default::default(),
            objects: None, schemas: Default::default(),
        })).unwrap();
        app.poll();
        assert!(app.tabs[0].error_highlight.is_none());
        assert!(app.tabs[0].result_error.is_none());
    }

    #[test]
    fn query_reply_updates_mode_used_by_run_current() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_optional_connection(&ctx, Preferences::default(), None, None);
        app.engine = "MySQL".into();
        app.connections = false;
        app.show_query();
        let (sender, receiver) = std::sync::mpsc::channel();
        app.worker.rx = receiver;
        let dialect = crate::sql::Dialect::Mysql(crate::sql::mysql::Mode {
            no_backslash_escapes: true, ansi_quotes: true,
        });
        sender.send(Ok(Payload::Query { dialect, report: Default::default(), objects: None, schemas: Default::default() })).unwrap();
        app.poll();
        assert_eq!(app.session_dialect, Some(dialect));
        app.tabs[0].sql = "SELECT 'a\\'; SELECT 2;".into();
        let caret = app.tabs[0].sql.chars().count();
        app.tabs[0].cursor = caret..caret;
        app.run_query(false);
        assert_eq!(app.prefs.history.first().map(String::as_str), Some("SELECT 2;"));
    }
}

#[cfg(test)]
mod double_click_target_tests {
    use super::*;
    #[test]
    fn rapid_clicks_across_adjacent_cells_do_not_edit() {
        check_clicks(101.0, false);
    }
    #[test]
    fn rapid_clicks_on_same_cell_start_edit() {
        check_clicks(99.0, true);
    }
    #[test]
    fn click_sequences_follow_shared_classification() {
        for (targets, gap, expected) in [
            (vec![0, 0, 1, 1, 0, 0], 0.1, 3),
            (vec![0, 0, 0, 0, 0, 0], 0.1, 1),
            (vec![0, 1, 1], 0.1, 1),
            (vec![0, 1, 0, 1], 0.1, 0),
            (vec![0, 0], 0.4, 1),
            (vec![0, 0], 0.6, 0),
        ] {
            let ctx = egui::Context::default();
            ctx.options_mut(|o| o.input_options.max_double_click_delay = 0.5);
            let mut activations = 0;
            let _ = ctx.run(egui::RawInput {
                time: Some(0.0),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0,100.0))),
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    for index in 0..2 {
                        let rect = egui::Rect::from_min_size(egui::pos2(index as f32*100.0, 0.0), egui::vec2(100.0,50.0));
                        ui.interact(rect, egui::Id::new(index), egui::Sense::click());
                    }
                });
            });
            for (click, target) in targets.into_iter().enumerate() {
                for pressed in [true, false] {
                    let pos = egui::pos2(25.0 + target as f32 * 100.0, 25.0);
                    let _ = ctx.run(egui::RawInput {
                        time: Some(1.0 + click as f64 * gap + if pressed { 0.0 } else { 0.02 }),
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0,100.0))),
                        events: vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                            pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default(),
                        }], ..Default::default()
                    }, |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            for index in 0..2 {
                                let rect = egui::Rect::from_min_size(egui::pos2(index as f32*100.0, 0.0), egui::vec2(100.0,50.0));
                                let response = ui.interact(rect, egui::Id::new(index), egui::Sense::click());
                                activations += usize::from(same_target_double_click(&response, egui::Id::new(("cell",index))));
                            }
                        });
                    });
                }
            }
            assert_eq!(activations, expected);
        }
    }
    fn check_clicks(second_x: f32, expected: bool) {
        let ctx = egui::Context::default();
        let mut confirmed = false;
        let mut pointer_double = false;
        let mut frame = |time: f64, x: f32, pressed: bool| {
            let pos = egui::pos2(x,20.0);
            let _ = ctx.run(egui::RawInput { time:Some(time), screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(300.0,100.0))), events:vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton { pos,button:egui::PointerButton::Primary,pressed,modifiers:Default::default() }],..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    for index in 0..2 {
                        let rect = egui::Rect::from_min_max(egui::pos2(index as f32*100.0,0.0),egui::pos2((index+1) as f32*100.0,50.0));
                        let response = ui.interact(rect,egui::Id::new(index),egui::Sense::click());
                        pointer_double |= response.double_clicked();
                        confirmed |= same_target_double_click(&response,egui::Id::new(("cell",index)));
                    }
                });
            });
        };
        frame(0.0,99.0,false); frame(0.1,99.0,true); frame(0.12,99.0,false);
        frame(0.2,second_x,true); frame(0.22,second_x,false);
        drop(frame);
        assert_eq!(pointer_double, expected, "shared classification must reject adjacent targets");
        assert_eq!(confirmed, expected, "only two clicks on the same cell count as a double-click");
    }
}

#[cfg(test)]
mod query_result_editing_tests {
    use super::*;

    fn settle(app: &mut Rustable) {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while app.pending.is_some() {
            assert!(Instant::now() < deadline, "worker timeout");
            app.poll();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn run(app: &mut Rustable, sql: &str) {
        app.view = View::Query;
        app.tabs[app.tab].sql = sql.into();
        app.tabs[app.tab].cursor = 0..0;
        app.run_query(true);
        settle(app);
        assert!(app.tabs[app.tab].result_error.is_none(), "{:?}", app.tabs[app.tab].result_error);
    }

    fn edit(app: &Rustable, row: usize, column: &str, text: &str) -> CellEdit {
        let grid = app.grid();
        let index = grid.columns.iter().position(|c| c == column).unwrap();
        CellEdit {
            bulk_rows: Vec::new(), bulk_changed: false, undo_initialized: false, insert_id: None, advance: 0,
            table: app.edit_table().to_owned(), row: grid.rows[row].clone(),
            original_value: grid.rows[row][index].clone(), column: column.into(),
            text: text.into(), kind: 3, focus: false, inspector: false,
        }
    }

    #[test]
    fn projected_results_save_by_composite_key_and_preserve_hidden_columns() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let conn = rusqlite::Connection::open(file.path()).unwrap();
        conn.execute_batch("CREATE TABLE customers(tenant INT, id INT, name TEXT, hidden TEXT DEFAULT 'keep', revision INT DEFAULT 0, PRIMARY KEY(tenant,id)); INSERT INTO customers(tenant,id,name) VALUES(1,2,'Ada'); CREATE TRIGGER bump AFTER UPDATE OF name ON customers BEGIN UPDATE customers SET revision=revision+1 WHERE tenant=NEW.tenant AND id=NEW.id; END;").unwrap();
        let ctx = egui::Context::default();
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(), Command::Open(Some(file.path().into())), None);
        settle(&mut app);
        app.safe = false;
        for sql in ["SELECT name FROM customers", "SELECT id,name FROM customers"] {
            run(&mut app, sql);
            assert!(!app.can_edit_rows());
            assert!(app.query_edit_target().unwrap().missing_key);
        }
        app.connections = false;
        app.selected = Some(0);
        app.row_selection.click(0, false, false, Some(0));
        let input = |events| egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input(vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui));
        });
        ctx.memory_mut(|memory| memory.request_focus(app.tabs[0].result_grid_focus.unwrap()));
        let _ = ctx.run(
            input(vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]),
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui));
            },
        );
        assert!(
            app.error
                .as_deref()
                .is_some_and(|message| message.contains("primary-key"))
        );
        assert!(app.edit.is_none());
        assert!(app.changes.is_empty());
        app.error = None;
        run(&mut app, "SELECT name,id,tenant,revision FROM customers");
        assert!(app.can_edit_rows());
        assert!(app.pending.is_none());
        app.edit = Some(edit(&app, 0, "name", "Grace"));
        assert!(app.finish_cell_edit());
        app.preview_changes(); settle(&mut app);
        assert!(app.error.is_none(), "{:?}", app.error);
        assert_eq!(app.protected_plan_for_test().readbacks.len(), 1);
        app.confirm_changes_for_test(); settle(&mut app);
        assert!(app.error.is_none(), "{:?}", app.error);
        assert_eq!(app.tabs[0].grid.rows[0], vec![Value::Text("Grace".into()), Value::Integer(2), Value::Integer(1), Value::Integer(1)]);
        assert_eq!(conn.query_row("SELECT hidden FROM customers", [], |r| r.get::<_,String>(0)).unwrap(), "keep");
        // A concurrent change to a selected value must still reject the save.
        app.edit = Some(edit(&app, 0, "name", "Stale"));
        assert!(app.finish_cell_edit());
        conn.execute("UPDATE customers SET name='Other'", []).unwrap();
        app.preview_changes(); settle(&mut app);
        app.confirm_changes_for_test(); settle(&mut app);
        assert!(app.error.is_some());
        assert!(!app.changes.is_empty());
    }

    #[test]
    fn command_save_reviews_result_edits_including_active_cell() {
        for (active_cell, preview) in [(false, false), (true, false), (false, true), (true, true)] {
            let file = tempfile::NamedTempFile::new().unwrap();
            let conn = rusqlite::Connection::open(file.path()).unwrap();
            conn.execute_batch("CREATE TABLE customers(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO customers VALUES(1, 'Ada');").unwrap();
            let ctx = egui::Context::default();
            let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(), Command::Open(Some(file.path().into())), None);
            settle(&mut app);
            app.connections = false;
            app.safe = false;
            run(&mut app, "SELECT * FROM customers");
            app.edit = Some(edit(&app, 0, "name", "Grace"));
            if !active_cell { assert!(app.finish_cell_edit()); }
            let _ = ctx.run(egui::RawInput {
                events: vec![egui::Event::Key {
                    key: if preview { egui::Key::P } else { egui::Key::S }, physical_key: None, pressed: true, repeat: false,
                    modifiers: if preview { egui::Modifiers::COMMAND | egui::Modifiers::SHIFT } else { egui::Modifiers::COMMAND },
                }], ..Default::default()
            }, |ctx| app.workspace_shortcuts(ctx));
            assert!(matches!(app.pending, Some(Pending::Plan(save)) if save != preview));
            settle(&mut app);
            assert_eq!(app.protection.modal_open(), preview);
            assert!(!app.navigator.open, "preview shortcut must not open the command palette");
            assert_eq!(app.changes.len(), usize::from(preview));
            assert!(app.edit.is_none());
            assert_eq!(conn.query_row("SELECT name FROM customers", [], |row| row.get::<_, String>(0)).unwrap(), if preview { "Ada" } else { "Grace" });
        }
    }

    #[test]
    fn review_refresh_must_keep_edits_from_another_tab() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let conn = rusqlite::Connection::open(file.path()).unwrap();
        conn.execute_batch("CREATE TABLE customers(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO customers VALUES(1, 'Ada'),(2, 'Grace');").unwrap();
        let ctx = egui::Context::default();
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(), Command::Open(Some(file.path().into())), None);
        settle(&mut app);
        run(&mut app, "SELECT * FROM customers WHERE id=1");
        app.edit = Some(edit(&app, 0, "name", "Pending"));
        assert!(app.finish_cell_edit());
        app.tabs.push(QueryTab::new(String::new()));
        app.tab = 1;
        run(&mut app, "SELECT * FROM customers WHERE id=2");
        assert_eq!(app.changes.len(), 1);
        run(&mut app, "SELECT * FROM customers WHERE id=2");
        assert_eq!(app.changes.len(), 1, "refreshing tab 2 must not discard tab 1's edit");
    }

    #[test]
    fn review_saved_result_must_include_trigger_changes() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let conn = rusqlite::Connection::open(file.path()).unwrap();
        conn.execute_batch("CREATE TABLE customers(id INTEGER PRIMARY KEY, name TEXT, revision INTEGER); INSERT INTO customers VALUES(1, 'Ada', 0); CREATE TRIGGER bump AFTER UPDATE OF name ON customers BEGIN UPDATE customers SET revision=revision+1 WHERE id=new.id; END;").unwrap();
        let ctx = egui::Context::default();
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(), Command::Open(Some(file.path().into())), None);
        settle(&mut app);
        run(&mut app, "SELECT * FROM customers");
        app.edit = Some(edit(&app, 0, "name", "Updated"));
        assert!(app.finish_cell_edit());
        app.confirm_changes_for_test(); settle(&mut app);
        app.confirm_changes_for_test(); settle(&mut app);
        assert!(app.changes.is_empty(), "{:?}", app.error);
        let revision: i64 = conn.query_row("SELECT revision FROM customers", [], |r| r.get(0)).unwrap();
        assert_eq!(revision, 1);
        assert_eq!(app.grid().rows[0][2], Value::Integer(revision), "result must show the actual saved row");
    }

    #[test]
    fn committed_save_with_changed_key_is_not_retryable_when_refresh_fails() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let conn = rusqlite::Connection::open(file.path()).unwrap();
        conn.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT, revision INTEGER); INSERT INTO t VALUES(1,'before',0); CREATE TRIGGER moved AFTER UPDATE OF name ON t BEGIN UPDATE t SET id=id+100, revision=revision+1 WHERE id=new.id; END;").unwrap();
        let ctx = egui::Context::default();
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(), Command::Open(Some(file.path().into())), None);
        settle(&mut app);
        run(&mut app, "SELECT * FROM t");
        app.edit = Some(edit(&app, 0, "name", "after"));
        assert!(app.finish_cell_edit());
        app.confirm_changes_for_test(); settle(&mut app);
        app.confirm_changes_for_test(); settle(&mut app);
        assert!(app.changes.is_empty());
        assert!(app.review.is_none());
        assert!(app.grid().rows.is_empty());
        assert!(!app.can_edit_rows());
        assert!(app.tabs[0].result_error.as_deref().unwrap().starts_with("Changes saved, but results could not be refreshed"));
        app.confirm_changes_for_test();
        assert!(app.pending.is_none());
        assert_eq!(conn.query_row("SELECT id,revision FROM t", [], |row| Ok((row.get::<_,i64>(0)?,row.get::<_,i64>(1)?))).unwrap(), (101,1));
    }

    #[test]
    fn review_main_query_must_not_update_shadowing_temp_table() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let observer = rusqlite::Connection::open(file.path()).unwrap();
        observer.execute_batch("CREATE TABLE customers(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO customers VALUES(1, 'Ada');").unwrap();
        let ctx = egui::Context::default();
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(),
            Command::Open(Some(file.path().into())), None);
        settle(&mut app);
        run(&mut app, "CREATE TEMP TABLE customers(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO temp.customers VALUES(1, 'Ada');");
        run(&mut app, "SELECT * FROM customers");
        assert!(!app.can_edit_rows(), "temp-table results must not inherit main-table editing metadata");
        run(&mut app, "SELECT * FROM main.customers");
        assert!(app.can_edit_rows());
        app.edit = Some(edit(&app, 0, "name", "Updated"));
        assert!(app.finish_cell_edit());
        app.confirm_changes_for_test(); settle(&mut app);
        app.confirm_changes_for_test(); settle(&mut app);
        assert!(app.changes.is_empty(), "{:?}", app.error);
        let actual: String = observer.query_row("SELECT name FROM customers WHERE id=1", [], |r| r.get(0)).unwrap();
        assert_eq!(actual, "Updated", "saving main.customers must update main, not a shadowing temp table");
    }

    #[test]
    fn select_star_result_edits_are_reviewed_saved_and_reflected_in_place() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let observer = rusqlite::Connection::open(file.path()).unwrap();
        observer.execute_batch("CREATE TABLE customers(id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT);
            INSERT INTO customers VALUES (123, 'Ada', 'ada@example.com'), (124, 'Grace', NULL);
            CREATE VIEW customer_names AS SELECT id, name FROM customers;").unwrap();
        let ctx = egui::Context::default();
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(),
            Command::Open(Some(file.path().into())), None);
        settle(&mut app);

        for read_only in ["SELECT id + 1, name FROM customers", "SELECT * FROM customer_names",
            "SELECT * FROM customers c JOIN customers d ON c.id = d.id", "SELECT 1; SELECT * FROM customers"] {
            run(&mut app, read_only);
            assert!(!app.can_edit_rows(), "{read_only} must stay read-only");
            assert_eq!(app.staged_table(), None);
        }

        run(&mut app, "SELECT * FROM customers WHERE id = 123");
        assert!(app.can_edit_rows());
        assert_eq!(app.edit_table(), "customers");
        // Detection is catalog-only and must not leave the worker busy.
        assert!(app.pending.is_none());

        let render = |app: &mut Rustable| {
            let output = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    app.query_result_footer(ui);
                    app.data_grid(ui);
                });
            });
            output.shapes.iter().filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            }).collect::<Vec<_>>().join("|")
        };
        assert!(render(&mut app).contains("1 row · editable"));

        app.edit = Some(edit(&app, 0, "name", "Ada Lovelace"));
        assert!(app.finish_cell_edit());
        assert_eq!(app.changes.len(), 1);
        let painted = render(&mut app);
        assert!(!painted.contains("Pending (1)"), "pending actions belong in the toolbar: {painted}");
        assert!(painted.contains("Ada Lovelace"), "staged value is shown over the result: {painted}");
        // Safe mode still blocks editing query results.
        app.safe = true;
        assert!(!app.can_edit_rows());
        app.safe = false;

        app.preview_changes();
        settle(&mut app);
        let review = app.review_sql.join("\n");
        assert!(review.contains("UPDATE main.\"customers\" SET \"name\" = 'Ada Lovelace'"), "{review}");
        app.confirm_changes_for_test();
        settle(&mut app);
        assert!(app.changes.is_empty(), "{:?}", app.error);
        let name: String = observer
            .query_row("SELECT name FROM customers WHERE id = 123", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(name, "Ada Lovelace");
        assert_eq!(app.grid().rows[0][1], Value::Text("Ada Lovelace".into()));
        assert!(app.can_edit_rows(), "the patched result remains editable");

        // A second edit uses the patched row as its original image.
        app.edit = Some(edit(&app, 0, "email", "ada@lovelace.dev"));
        assert!(app.finish_cell_edit());
        app.confirm_changes_for_test();
        settle(&mut app);
        app.confirm_changes_for_test();
        settle(&mut app);
        assert!(app.changes.is_empty(), "{:?}", app.error);
        let email: String = observer
            .query_row("SELECT email FROM customers WHERE id = 123", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(email, "ada@lovelace.dev");

        // Concurrent changes are still caught by the full-row precondition.
        observer.execute("UPDATE customers SET email = 'changed@elsewhere' WHERE id = 123", []).unwrap();
        app.edit = Some(edit(&app, 0, "name", "Stale"));
        assert!(app.finish_cell_edit());
        app.confirm_changes_for_test();
        settle(&mut app);
        app.confirm_changes_for_test();
        settle(&mut app);
        assert_eq!(app.changes.len(), 1, "a stale row must not be overwritten");
        let name: String = observer
            .query_row("SELECT name FROM customers WHERE id = 123", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(name, "Ada Lovelace");
        app.discard_changes();

        // Re-running stages the open draft and preserves pending changes across tables.
        run(&mut app, "SELECT * FROM customers WHERE id = 123");
        app.edit = Some(edit(&app, 0, "name", "Discard me"));
        assert!(app.finish_cell_edit());
        app.edit = Some(edit(&app, 0, "email", "draft"));
        app.changes.push(Change::Cell { original_columns: None, table: "other".into(), column: "x".into(), original: vec![Value::Integer(1)], value: Value::Integer(2) });
        run(&mut app, "SELECT * FROM customers WHERE id = 123");
        assert!(app.edit.is_none());
        assert_eq!(app.changes.len(), 3);
        assert!(app.changes.iter().any(|change| change.table() == "other"));
        assert!(app.changes.iter().any(|change| matches!(change, Change::Cell { column, value: Value::Text(value), .. } if column == "email" && value == "draft")));
        assert_eq!(app.grid().rows[0][1], Value::Text("Ada Lovelace".into()));
        app.changes.clear();

        // Deleting a row from a query result removes it after saving.
        run(&mut app, "SELECT * FROM customers ORDER BY id");
        app.row_selection.click(1, false, false, None);
        app.set_selected_rows_deleted(true);
        assert_eq!(app.changes.len(), 1);
        app.confirm_changes_for_test();
        settle(&mut app);
        app.confirm_changes_for_test();
        settle(&mut app);
        assert!(app.changes.is_empty(), "{:?}", app.error);
        assert_eq!(app.grid().rows.len(), 1);
        let remaining: i64 = observer.query_row("SELECT count(*) FROM customers", [], |r| r.get(0)).unwrap();
        assert_eq!(remaining, 1);
    }
}

#[cfg(test)]
mod postgres_query_result_editing_tests {
    use super::*;

    #[test]
    #[ignore = "requires disposable PostgreSQL QA on localhost54329 with RUSTABLE_POSTGRES_QA=1"]
    fn live_postgres_unqualified_select_star_edits_resolve_through_search_path() {
        assert_eq!(std::env::var("RUSTABLE_POSTGRES_QA").as_deref(), Ok("1"));
        let mut observer = ::postgres::Client::connect(
            "host=127.0.0.1 port=54329 dbname=rustable_qa user=postgres password=rustable_qa_only",
            ::postgres::NoTls).unwrap();
        observer.batch_execute("CREATE EXTENSION IF NOT EXISTS citext; DROP TABLE IF EXISTS public.rustable_result_edit;
            CREATE TABLE public.rustable_result_edit(id integer PRIMARY KEY, name citext NOT NULL, amount numeric(12,2), seen timestamptz, created integer GENERATED ALWAYS AS IDENTITY, doc jsonb);
            INSERT INTO public.rustable_result_edit(id, name, amount, seen) VALUES (123, 'before', 12.50, '2024-02-29 12:00:00+00');
            UPDATE public.rustable_result_edit SET doc = '{\"b\": [1, 2], \"a\": 12345678901234567890.5}';").unwrap();
        let ctx = egui::Context::default();
        let config = crate::connection::PostgresConfig {
            host: "127.0.0.1".into(), port: 54329, database: "rustable_qa".into(),
            password: "rustable_qa_only".into(), tls: crate::connection::PostgresTlsMode::Disable, ..Default::default()
        };
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(), Command::OpenPostgres(config), None);
        let settle = |app: &mut Rustable| {
            let deadline = Instant::now() + std::time::Duration::from_secs(10);
            while app.pending.is_some() {
                assert!(Instant::now() < deadline, "worker timeout");
                app.poll();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        settle(&mut app);
        app.view = View::Query;
        app.tabs[0].sql = "SELECT * FROM rustable_result_edit WHERE id = 123".into();
        app.run_query(true);
        settle(&mut app);
        assert!(app.tabs[0].result_error.is_none(), "{:?}", app.tabs[0].result_error);
        assert!(app.can_edit_rows(), "{:?}", app.tabs[0].edit_target);
        assert_eq!(app.edit_table(), "\"public\".\"rustable_result_edit\"");
        assert!(app.edit_columns().iter().any(|c| c.name == "created" && c.generated));
        let grid = app.grid();
        let name = grid.columns.iter().position(|c| c == "name").unwrap();
        assert_eq!(grid.rows[0][name], Value::Text("before".into()));
        app.connections = false;
        app.selected = app.row_selection.click(0, false, false, None);
        app.row_selection.cell_column = name;
        let input = |events| egui::RawInput { events,
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))),
            ..Default::default() };
        let _ = ctx.run(input(vec![]), |ctx| { egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui)); });
        ctx.memory_mut(|m| m.request_focus(app.tabs[0].result_grid_focus.unwrap()));
        let _ = ctx.run(input(vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None,
            pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui));
        });
        let edit = app.edit.as_mut().expect("citext query result must open the cell editor");
        assert_eq!(edit.column, "name");
        assert_eq!(edit.text, "before");
        edit.text = "after".into();
        assert!(app.finish_cell_edit());
        {
            let (column, text) = ("amount", "99.95");
            let index = grid.columns.iter().position(|c| c == column).unwrap();
            app.edit = Some(CellEdit { bulk_rows: Vec::new(), bulk_changed: false, undo_initialized: false, insert_id: None, advance: 0,
                table: app.edit_table().to_owned(), row: grid.rows[0].clone(), original_value: grid.rows[0][index].clone(),
                column: column.into(), text: text.into(), kind: 3, focus: false, inspector: false });
            assert!(app.finish_cell_edit());
        }
        let doc = grid.columns.iter().position(|c| c == "doc").unwrap();
        app.open_json_editor(0, doc);
        let editor = app.json_editor.as_mut().unwrap();
        assert!(editor.writable && editor.strict, "jsonb is recognized from the catalog type");
        editor.text = editor.text.replace("2\n", "3\n");
        let value = editor.staged_value().unwrap();
        app.stage_json(value);
        assert_eq!(app.changes.len(), 3);
        let seen = grid.columns.iter().position(|c| c == "seen").unwrap();
        app.open_date_picker(0, seen);
        let picker = app.date_picker.as_mut().unwrap();
        assert_eq!(picker.kind, crate::date_picker::Kind::DateTimeTz);
        assert_eq!(picker.text, "2024-02-29 12:00:00+00");
        picker.text = "2024-03-01 09:30:00+05:30".into();
        let value = picker.staged_value().unwrap();
        let target = app.date_picker.take().unwrap().target;
        app.stage_picked_value(target, value, "Date");
        assert_eq!(app.changes.len(), 4);
        app.preview_changes();
        settle(&mut app);
        let review = app.review_sql.join("\n");
        assert!(review.contains("UPDATE \"public\".\"rustable_result_edit\" SET"), "{review}");
        app.confirm_changes_for_test();
        settle(&mut app);
        assert!(app.changes.is_empty(), "{:?}", app.error);
        let row = observer.query_one("SELECT name, amount::text FROM public.rustable_result_edit WHERE id = 123", &[]).unwrap();
        assert_eq!((row.get::<_, String>(0), row.get::<_, String>(1)), ("after".into(), "99.95".into()));
        let doc: String = observer.query_one("SELECT doc::text FROM public.rustable_result_edit WHERE id = 123", &[]).unwrap().get(0);
        assert_eq!(doc, r#"{"a": 12345678901234567890.5, "b": [1, 3]}"#);
        let seen: String = observer.query_one("SELECT to_char(seen AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS') FROM public.rustable_result_edit WHERE id = 123", &[]).unwrap().get(0);
        assert_eq!(seen, "2024-03-01 04:00:00");
        let name = app.grid().columns.iter().position(|c| c == "name").unwrap();
        assert_eq!(app.grid().rows[0][name], Value::Text("after".into()));
        observer.batch_execute("DROP TABLE public.rustable_result_edit").unwrap();
    }
}

#[cfg(test)]
mod json_editor_tests {
    use super::*;

    fn settle(app: &mut Rustable) {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while app.pending.is_some() {
            assert!(Instant::now() < deadline, "worker timeout");
            app.poll();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn json_cells_open_formatted_stage_compact_and_save_through_review() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let observer = rusqlite::Connection::open(file.path()).unwrap();
        observer.execute_batch(r#"CREATE TABLE docs(id INTEGER PRIMARY KEY, doc JSON NOT NULL, note TEXT);
            INSERT INTO docs VALUES (1, '{"name":"Ada","tags":["math"],"n":12345678901234567890.5}', '[1,2]');"#).unwrap();
        let ctx = egui::Context::default();
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(),
            Command::Open(Some(file.path().into())), None);
        settle(&mut app);
        app.view = View::Query;
        app.tabs[0].sql = "SELECT * FROM docs".into();
        app.run_query(true);
        settle(&mut app);
        assert!(app.can_edit_rows());

        app.open_json_editor(0, 1);
        let editor = app.json_editor.as_mut().unwrap();
        assert!(editor.writable && editor.strict && !editor.nullable);
        assert!(editor.text.starts_with("{\n  \"name\": \"Ada\""), "{}", editor.text);
        // Modals size themselves invisibly on their first frame.
        let _ = ctx.run(egui::RawInput::default(), |ctx| app.json_window(ctx));
        let painted = ctx.run(egui::RawInput::default(), |ctx| app.json_window(ctx)).shapes.iter()
            .filter_map(|shape| match &shape.shape { egui::Shape::Text(text) => Some(text.galley.text().to_owned()), _ => None })
            .collect::<Vec<_>>().join("|");
        assert!(painted.contains("Edit JSON") && painted.contains("Valid JSON"), "{painted}");
        assert!(app.dialog_owns_workspace_shortcuts());

        let editor = app.json_editor.as_mut().unwrap();
        editor.text = editor.text.replace("\"math\"", "\"math\", \"computing\"");
        let value = editor.staged_value().unwrap();
        assert_eq!(value, Value::Text(r#"{"name":"Ada","tags":["math","computing"],"n":12345678901234567890.5}"#.into()));
        app.stage_json(value);
        assert!(app.json_editor.is_none());
        assert_eq!(app.changes.len(), 1);

        // A text column holding JSON can be edited too; invalid JSON is allowed there.
        app.open_json_editor(0, 2);
        let editor = app.json_editor.as_mut().unwrap();
        assert!(editor.writable && !editor.strict && editor.nullable);
        editor.null = true;
        let value = editor.staged_value().unwrap();
        app.stage_json(value);
        assert_eq!(app.changes.len(), 2);

        app.preview_changes();
        settle(&mut app);
        app.confirm_changes_for_test();
        settle(&mut app);
        assert!(app.changes.is_empty(), "{:?}", app.error);
        let (doc, note): (String, Option<String>) = observer
            .query_row("SELECT doc, note FROM docs WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(
            doc,
            r#"{"name":"Ada","tags":["math","computing"],"n":12345678901234567890.5}"#
        );
        assert_eq!(note, None);

        // Read-only results still open a viewer.
        app.tabs[0].sql = "SELECT doc FROM docs".into();
        app.run_query(true);
        settle(&mut app);
        app.open_json_editor(0, 0);
        assert!(!app.json_editor.as_ref().unwrap().writable);
    }
}

#[cfg(test)]
mod date_picker_tests {
    use super::*;

    fn settle(app: &mut Rustable) {
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while app.pending.is_some() {
            assert!(Instant::now() < deadline, "worker timeout");
            app.poll();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn painted(output: egui::FullOutput) -> String {
        output.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        }).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn date_cells_open_a_calendar_and_save_through_review() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let observer = rusqlite::Connection::open(file.path()).unwrap();
        observer.execute_batch("CREATE TABLE events(id INTEGER PRIMARY KEY, day DATE NOT NULL, at DATETIME, label TEXT);
            INSERT INTO events VALUES (1, '2024-02-29', '2024-02-29 12:34:56', 'x');").unwrap();
        let ctx = egui::Context::default();
        let mut app = Rustable::with_initial_connection(&ctx, Preferences::default(),
            Command::Open(Some(file.path().into())), None);
        settle(&mut app);
        app.view = View::Query;
        app.tabs[0].sql = "SELECT * FROM events".into();
        app.run_query(true);
        settle(&mut app);

        // Text columns never get a picker.
        app.open_date_picker(0, 3);
        assert!(app.date_picker.is_none());

        // The inline editor for a date column shows the calendar button.
        app.edit = Some(CellEdit { bulk_rows: Vec::new(), bulk_changed: false, undo_initialized: false, insert_id: None, advance: 0,
            table: app.edit_table().to_owned(), row: app.grid().rows[0].clone(), original_value: app.grid().rows[0][1].clone(),
            column: "day".into(), text: "2024-02-29".into(), kind: 3, focus: false, inspector: false });
        for _ in 0..2 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| { egui::CentralPanel::default().show(ctx, |ui| app.data_grid(ui)); });
        }
        app.edit = None;

        app.open_date_picker(0, 1);
        let picker = app.date_picker.as_ref().unwrap();
        assert_eq!(picker.kind, crate::date_picker::Kind::Date);
        assert!(!picker.nullable);
        let _ = ctx.run(egui::RawInput::default(), |ctx| app.date_window(ctx));
        let text = painted(ctx.run(egui::RawInput::default(), |ctx| app.date_window(ctx)));
        assert!(text.contains("Choose date") && text.contains("February 2024") && text.contains("Today"), "{text}");
        assert!(app.dialog_owns_workspace_shortcuts());
        let picker = app.date_picker.as_mut().unwrap();
        picker.text = "2024-03-01".into();
        let value = picker.staged_value().unwrap();
        let target = app.date_picker.take().unwrap().target;
        app.stage_picked_value(target, value, "Date");

        app.open_date_picker(0, 2);
        let picker = app.date_picker.as_mut().unwrap();
        assert_eq!(picker.kind, crate::date_picker::Kind::DateTime);
        assert!(picker.nullable);
        let text = { let _ = ctx.run(egui::RawInput::default(), |ctx| app.date_window(ctx)); painted(ctx.run(egui::RawInput::default(), |ctx| app.date_window(ctx))) };
        assert!(text.contains("Choose date and time") && text.contains("Time") && text.contains("Now"), "{text}");
        let picker = app.date_picker.as_mut().unwrap();
        picker.text = "2024-03-01T08:15".into();
        let value = picker.staged_value().unwrap();
        let target = app.date_picker.take().unwrap().target;
        app.stage_picked_value(target, value, "Date");
        assert_eq!(app.changes.len(), 2);

        app.preview_changes();
        settle(&mut app);
        app.confirm_changes_for_test();
        settle(&mut app);
        assert!(app.changes.is_empty(), "{:?}", app.error);
        let (day, at): (String, String) = observer
            .query_row("SELECT day, at FROM events WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(
            (day.as_str(), at.as_str()),
            ("2024-03-01", "2024-03-01 08:15:00")
        );

        // "Set now" on several selected query-result rows uses the result's
        // column metadata (not the Data view's) and stages one value per row.
        observer.execute("INSERT INTO events VALUES (2, '2024-01-01', NULL, 'y')", []).unwrap();
        app.run_query(true);
        settle(&mut app);
        app.row_selection.click(0, false, false, None);
        app.row_selection.click(1, false, true, Some(0));
        assert_eq!(app.row_selection.rows.len(), 2);
        let now = crate::date_picker::now_text(crate::date_picker::Kind::DateTime);
        app.set_bulk_constant(2, Some(now.clone()));
        assert_eq!(app.changes.len(), 2, "{:?}", app.error);
        assert!(app.changes.iter().all(|c| matches!(c, Change::Cell { column, value: Value::Text(v), .. } if column == "at" && *v == now)));
        app.set_bulk_constant(1, None);
        assert_eq!(app.changes.len(), 2, "NOT NULL columns refuse a NULL constant");
    }
}

#[cfg(all(feature = "qa", not(target_arch = "wasm32")))]
#[path = "native_performance_fixture.rs"]
mod native_performance_fixture;

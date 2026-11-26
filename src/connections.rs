//! Saved connection manager. Credentials and unfinished forms stay in memory only.
#[cfg(all(feature = "qa", not(target_arch = "wasm32")))]
#[path = "connection_tls_qa.rs"]
mod connection_tls_qa;
use super::*;
use crate::connection_probe::{Event as ProbeEvent, Probe, ProbeField};
use crate::connection_profiles::{
    ConnectionKind, GroupId, PostgresProfile, Profile, ProfileId, SshOptions,
};
use crate::credential_store::{Operation as CredentialOperation, Purpose as CredentialPurpose, Worker as CredentialWorker};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListSelection {
    Profile(ProfileId),
    Group(Option<GroupId>),
}

/// Destination captured when a background connection file picker opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProfileFile {
    Sqlite,
    SshKey,
    Ca,
    ClientCertificate,
    ClientKey,
    SentinelCa,
    SentinelCertificate,
    SentinelKey,
}

#[derive(Default)]
pub(super) struct Manager {
    selection: Option<ListSelection>,
    pending_delete: Option<ProfileId>,
    #[cfg(not(target_arch = "wasm32"))]
    tableplus_import: Option<crate::tableplus_import::Dialog>,
    import_notice: Option<String>,
    draft: Option<Profile>,
    new_connection: Option<crate::icons::DatabaseEngine>,
    password: String,
    sentinel_password: String,
    sentinel_password_revision: u64,
    sentinel_saved_password_revision: Option<u64>,
    sentinel_saved_feedback_revision: Option<u64>,
    generation: u64,
    focus_group_name: bool,
    search: String,
    scroll_to_profile: Option<ProfileId>,
    rename_group: Option<(GroupId, String)>,
    collapsed_groups: std::collections::HashSet<Option<GroupId>>,
    error: Option<String>,
    saved_feedback: Option<(Profile, u64)>,
    probe: Option<Probe>,
    probe_snapshot: Option<(Profile, String, String)>,
    probe_status: Vec<(ProbeField, FieldStatus)>,
    probe_message: Option<String>,
    credentials: Option<CredentialWorker>,
    credential_pending: Vec<CredentialPending>,
    credential_latest: std::collections::HashMap<(ProfileId, CredentialPurpose), u64>,
    credential_delete_retry: std::collections::HashSet<(ProfileId, CredentialPurpose)>,
    password_revision: u64,
    saved_password_revision: Option<u64>,
}
#[derive(Clone, Copy)]
enum CredentialKind {
    Read(u64),
    Write,
    Delete,
}
struct CredentialPending {
    token: u64,
    id: ProfileId,
    purpose: CredentialPurpose,
    generation: u64,
    kind: CredentialKind,
}
#[derive(Clone, Debug, PartialEq)]
enum FieldStatus {
    Running,
    Success,
    Failed(String),
}
fn remembers(profile: &Profile, purpose: CredentialPurpose) -> bool {
    match purpose {
        CredentialPurpose::Database => profile.remember_password,
        CredentialPurpose::RedisSentinel => matches!(&profile.connection, ConnectionKind::Redis(settings) if settings.sentinel.as_ref().is_some_and(|s| s.remember_password)),
    }
}
fn set_remember(profile: &mut Profile, purpose: CredentialPurpose, value: bool) {
    match purpose {
        CredentialPurpose::Database => profile.remember_password = value,
        CredentialPurpose::RedisSentinel => if let ConnectionKind::Redis(settings) = &mut profile.connection && let Some(sentinel) = &mut settings.sentinel { sentinel.remember_password = value; },
    }
}
impl Manager {
    pub(super) fn reveal_profile(&mut self, id: ProfileId, profiles: &crate::connection_profiles::ConnectionProfiles) {
        let Some(profile) = profiles.profile(id) else {
            self.error = Some("This connection's saved profile was removed. The live session is still connected.".into());
            return;
        };
        let already_selected = self.draft.as_ref().is_some_and(|draft| draft.id == id);
        if !already_selected && (self.dirty(profiles) || !self.password.is_empty() || !self.sentinel_password.is_empty()) {
            self.error = Some("Save or discard the current connection form before selecting the active connection.".into());
            return;
        }
        if !already_selected {
            self.select(profile.clone());
        }
        self.selection = Some(ListSelection::Profile(id));
        self.search.clear();
        self.collapsed_groups.remove(&profile.group);
        self.scroll_to_profile = Some(id);
    }
    fn queue_credential(&mut self, id: ProfileId, operation: CredentialOperation) {
        self.queue_credential_for(id, CredentialPurpose::Database, operation);
    }
    fn password_revision_for(&self, purpose: CredentialPurpose) -> u64 {
        match purpose { CredentialPurpose::Database => self.password_revision, CredentialPurpose::RedisSentinel => self.sentinel_password_revision }
    }
    fn queue_credential_for(&mut self, id: ProfileId, purpose: CredentialPurpose, operation: CredentialOperation) {
        let kind = match &operation {
            CredentialOperation::Read => CredentialKind::Read(self.password_revision_for(purpose)),
            CredentialOperation::Write(_) => CredentialKind::Write,
            CredentialOperation::Delete => CredentialKind::Delete,
        };
        let worker = self.credentials.get_or_insert_with(CredentialWorker::new);
        let token = match purpose { CredentialPurpose::Database => worker.request(id, operation), CredentialPurpose::RedisSentinel => worker.request_for(id, purpose, operation) };
        if !matches!(kind, CredentialKind::Read(_)) {
            self.credential_latest.insert((id, purpose), token);
        }
        self.credential_pending.push(CredentialPending {
            token,
            id,
            purpose,
            generation: self.generation,
            kind,
        });
    }
    fn loading_password(&self) -> bool {
        self.credential_pending.iter().any(|pending| pending.generation == self.generation && matches!(pending.kind, CredentialKind::Read(revision) if revision == self.password_revision_for(pending.purpose)))
    }

    fn invalidate_probe(&mut self) {
        self.probe = None;
        self.probe_snapshot = None;
        self.probe_status.clear();
        self.probe_message = None;
    }
    fn poll_probe(&mut self) {
        if self
            .probe_snapshot
            .as_ref()
            .is_some_and(|(profile, password, sentinel_password)| {
                self.draft.as_ref() != Some(profile) || &self.password != password || &self.sentinel_password != sentinel_password
            })
        {
            self.invalidate_probe();
            return;
        }
        while let Some(event) = self.probe.as_ref().and_then(Probe::poll) {
            self.apply_probe_event(event);
        }
    }
    fn apply_probe_event(&mut self, event: ProbeEvent) {
        let (fields, status) = match event {
            ProbeEvent::Running(fields) => (fields, FieldStatus::Running),
            ProbeEvent::Success(fields) => (fields, FieldStatus::Success),
            ProbeEvent::Failed(fields, message) => {
                self.probe_message = Some(message.clone());
                (fields, FieldStatus::Failed(message))
            }
            ProbeEvent::Finished => {
                self.probe = None;
                self.probe_status
                    .retain(|(_, status)| !matches!(status, FieldStatus::Running));
                if self.probe_message.is_none() {
                    let transport = self.draft.as_ref().and_then(|draft| match &draft.connection {
                        ConnectionKind::Mysql(profile) | ConnectionKind::MariaDb(profile) => Some(profile.tls),
                        ConnectionKind::Postgres(profile) => {
                            self.probe_message = Some(format!("Connection test succeeded · TLS mode: {}", profile.tls.label()));
                            None
                        },
                        ConnectionKind::Redis(profile) => {
                            self.probe_message = Some(if let Some(sentinel) = &profile.sentinel {
                                format!("Connection test succeeded · Primary TLS: {} · Sentinel TLS: {}", profile.tls_mode().label(), crate::redis_settings::TlsMode::from_flags(sentinel.tls, sentinel.verify_tls).label())
                            } else { format!("Connection test succeeded · TLS mode: {}", profile.tls_mode().label()) });
                            None
                        },
                        ConnectionKind::SQLite { .. } => None,
                    });
                    self.probe_message.get_or_insert_with(|| match transport {
                        Some(true) => "Connection test succeeded · TLS verified",
                        Some(false) => "Connection test succeeded · Database TLS disabled",
                        None => "Connection test succeeded",
                    }.into());
                }
                return;
            }
        };
        for field in fields {
            if let Some((_, previous)) = self.probe_status.iter_mut().find(|(key, _)| *key == field)
            {
                *previous = status.clone();
            } else {
                self.probe_status.push((field, status.clone()));
            }
        }
    }
    fn start_probe(&mut self, ctx: &egui::Context) {
        self.invalidate_probe();
        if let Some(profile) = &self.draft {
            self.probe_snapshot = Some((profile.clone(), self.password.clone(), self.sentinel_password.clone()));
            self.probe = Some(Probe::start_with_sentinel(
                profile.connection.clone(),
                self.password.clone(),
                self.sentinel_password.clone(),
                ctx.clone(),
            ));
        }
    }

    fn select(&mut self, profile: Profile) {
        self.selection = Some(ListSelection::Profile(profile.id));
        self.invalidate_probe();
        self.generation = self.generation.wrapping_add(1);
        self.password.clear();
        self.sentinel_password.clear();
        self.sentinel_password_revision = self.sentinel_password_revision.wrapping_add(1);
        self.sentinel_saved_password_revision = Some(self.sentinel_password_revision);
        self.password_revision = self.password_revision.wrapping_add(1);
        self.saved_password_revision = Some(self.password_revision);
        let load = profile.remember_password && profile.id.0 != 0;
        let load_sentinel = remembers(&profile, CredentialPurpose::RedisSentinel) && profile.id.0 != 0;
        let id = profile.id;
        self.draft = Some(profile);
        self.error = None;
        if load {
            self.queue_credential(id, CredentialOperation::Read);
        }
        if load_sentinel { self.queue_credential_for(id, CredentialPurpose::RedisSentinel, CredentialOperation::Read); }
    }
    pub(super) fn set_path(&mut self, generation: u64, field: ProfileFile, path: PathBuf) {
        if self.generation != generation { return; }
        let Some(draft) = &mut self.draft else { return; };
        match (&mut draft.connection, field) {
            (ConnectionKind::SQLite { path: target }, ProfileFile::Sqlite) => *target = path,
            (ConnectionKind::Mysql(config) | ConnectionKind::MariaDb(config), ProfileFile::Ca) => config.root_certificate = Some(path),
            (ConnectionKind::Mysql(config) | ConnectionKind::MariaDb(config), ProfileFile::SshKey) => {
                if let Some(ssh) = &mut config.ssh { ssh.identity_file = Some(path); }
            }
            (ConnectionKind::Postgres(config), ProfileFile::SshKey) => {
                if let Some(ssh) = &mut config.ssh { ssh.identity_file = Some(path); }
            }
            (ConnectionKind::Redis(config), field) => match field {
                ProfileFile::Ca => config.root_certificate = Some(path),
                ProfileFile::ClientCertificate => config.client_certificate = Some(path),
                ProfileFile::ClientKey => config.client_key = Some(path),
                ProfileFile::SshKey => if let Some(ssh) = &mut config.ssh { ssh.identity_file = Some(path); },
                ProfileFile::SentinelCa | ProfileFile::SentinelCertificate | ProfileFile::SentinelKey => {
                    if let Some(sentinel) = &mut config.sentinel {
                        match field {
                            ProfileFile::SentinelCa => sentinel.root_certificate = Some(path),
                            ProfileFile::SentinelCertificate => sentinel.client_certificate = Some(path),
                            ProfileFile::SentinelKey => sentinel.client_key = Some(path),
                            _ => unreachable!(),
                        }
                    }
                }
                ProfileFile::Sqlite => {}
            },
            _ => {}
        }
        self.invalidate_probe();
    }
    fn dirty(&self, profiles: &crate::connection_profiles::ConnectionProfiles) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| profiles.profile(draft.id) != Some(draft)
                || self.saved_password_revision != Some(self.password_revision)
                || self.sentinel_saved_password_revision != Some(self.sentinel_password_revision))
    }
}

pub(super) fn migrate_recent(prefs: &mut Preferences) {
    if prefs.connections_migrated {
        return;
    }
    for path in &prefs.recent {
        if prefs.saved_connections.profiles.iter().any(|profile| matches!(&profile.connection, ConnectionKind::SQLite { path: existing } if existing == path)) { continue; }
        let mut profile = Profile::draft(
            path.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            ConnectionKind::SQLite { path: path.clone() },
        );
        if let Some(style) = prefs.connection_styles.get(&path.display().to_string()) {
            profile.environment = style.environment.clone();
            profile.color = style.color;
        }
        let _ = prefs.saved_connections.add_profile(profile);
    }
    prefs.connections_migrated = true;
}

#[derive(Clone, Copy)]
enum Drag {
    Profile(ProfileId),
    Group(GroupId),
}
enum Action {
    NewMysql(bool),
    NewRedis,
    Select(ProfileId),
    SelectAndOpen(ProfileId),
    New(bool),
    Save(bool),
    OpenWindow,
    Discard,
    RequestDelete(ProfileId),
    Delete(ProfileId),
    Duplicate(ProfileId),
    Move(ProfileId, Option<GroupId>, usize),
    MoveGroup(GroupId, usize),
    DeleteGroup(GroupId),
    RenameGroup(GroupId, String),
    AddGroup,
}

fn form_checkbox(ui: &mut egui::Ui, checked: &mut bool, text: &str) -> egui::Response {
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for visual in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
        ] {
            visual.corner_radius = egui::CornerRadius::same(3);
        }
        ui.checkbox(checked, text)
    })
    .inner
}

fn form_card(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .corner_radius(12.0)
        .inner_margin(12.0)
}

fn form_section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).strong());
    ui.add_space(3.0);
}

fn form_row(ui: &mut egui::Ui, label: &str, content: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.allocate_ui_with_layout(egui::vec2(104.0, 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(label).weak()).wrap_mode(egui::TextWrapMode::Extend));
        });
        ui.scope(|ui| {
            ui.set_min_width(ui.available_width());
            content(ui);
        }).response
    }).inner
}

fn status_row(
    ui: &mut egui::Ui,
    label: &str,
    field: Option<ProbeField>,
    content: impl FnOnce(&mut egui::Ui),
) {
    let status = field.and_then(|field| {
        ui.ctx()
            .data(|data| {
                data.get_temp::<Vec<(ProbeField, FieldStatus)>>(egui::Id::new(
                    "connection-probe-status",
                ))
            })
            .and_then(|states| {
                states
                    .into_iter()
                    .find(|(key, _)| *key == field)
                    .map(|(_, status)| status)
            })
    });
    let fill = match &status {
        Some(FieldStatus::Success) => Some(if ui.visuals().dark_mode {
            Color32::from_rgb(31, 55, 41)
        } else { Color32::from_rgb(231, 245, 235) }),
        Some(FieldStatus::Failed(_)) => Some(if ui.visuals().dark_mode {
            Color32::from_rgb(65, 35, 39)
        } else { Color32::from_rgb(253, 234, 234) }),
        _ => None,
    };
    let response = form_row(ui, label, |ui| {
        if let Some(fill) = fill {
            let visuals = ui.visuals_mut();
            visuals.extreme_bg_color = fill;
            for widget in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered,
                &mut visuals.widgets.active, &mut visuals.widgets.open] {
                widget.bg_fill = fill;
                widget.weak_bg_fill = fill;
            }
        }
        content(ui);
    });
    if let Some(status) = status {
        let tooltip = match status {
            FieldStatus::Running => "Testing…".to_owned(),
            FieldStatus::Success => "Verified".to_owned(),
            FieldStatus::Failed(message) => message,
        };
        response.on_hover_text(tooltip);
    }
}

fn form_text(
    ui: &mut egui::Ui,
    label: &str,
    text: &mut String,
    password: bool,
    field: Option<ProbeField>,
) -> bool {
    let mut changed = false;
    status_row(ui, label, field, |ui| {
        let field = egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.add_sized(
                    [ui.available_width(), 18.0],
                    TextEdit::singleline(text)
                        .desired_width(ui.available_width())
                        .password(password)
                        .frame(false)
                        .margin(egui::Margin::ZERO),
                )
            });
        changed = field.inner.changed();
        if field.inner.has_focus() {
            ui.painter().rect_stroke(
                field.response.rect,
                6.0,
                ui.visuals().selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
    });
    changed
}

/// A path field and its Browse action share one outline and one height.
fn form_path(ui: &mut egui::Ui, label: &str, path: &mut Option<PathBuf>, field: ProfileFile, pick: &mut Option<ProfileFile>) {
    let mut text = path.as_ref().map(|path| path.display().to_string()).unwrap_or_default();
    status_row(ui, label, Some(ProbeField::Tls), |ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
        let split = rect.right() - 84.0_f32.min(rect.width() * 0.45);
        let input_rect = egui::Rect::from_min_max(rect.min, egui::pos2(split, rect.bottom()));
        let button_rect = egui::Rect::from_min_max(egui::pos2(split, rect.top()), rect.max);
        ui.painter().rect_filled(rect, 6.0, ui.visuals().extreme_bg_color);
        let input = ui.put(input_rect.shrink2(egui::vec2(8.0, 4.0)), TextEdit::singleline(&mut text)
            .desired_width(input_rect.width() - 16.0).frame(false).margin(egui::Margin::ZERO)
            .vertical_align(egui::Align::Center));
        if input.changed() { *path = (!text.is_empty()).then(|| PathBuf::from(text)); }
        let button = ui.scope(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(8.0, 4.0);
            let widgets = &mut ui.visuals_mut().widgets;
            for widget in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
                widget.expansion = 0.0;
            }
            ui.put(button_rect, egui::Button::new("Browse…").wrap_mode(egui::TextWrapMode::Extend)
                .corner_radius(egui::CornerRadius { nw: 0, sw: 0, ne: 6, se: 6 })
                .stroke(egui::Stroke::NONE).min_size(button_rect.size()))
        }).inner.on_hover_text(format!("Choose {label}"));
        if button.clicked() { *pick = Some(field); }
        let border = ui.visuals().widgets.noninteractive.bg_stroke;
        ui.painter().line_segment([egui::pos2(split, rect.top() + 1.0), egui::pos2(split, rect.bottom() - 1.0)], border);
        ui.painter().rect_stroke(rect, 6.0, if input.has_focus() || button.has_focus() {
            ui.visuals().selection.stroke
        } else { border }, egui::StrokeKind::Inside);
    });
}

fn cluster_seeds_form(ui: &mut egui::Ui, seeds: &mut Vec<crate::redis_settings::SentinelSeed>, generation: u64) -> bool {
    let mut valid = true;
    let mut remove = None;
    let row_id = ui.make_persistent_id(("cluster-seed-ids", generation));
    let (mut ids, mut next) = ui.ctx().data_mut(|data| data.get_temp::<(Vec<u64>, u64)>(row_id)).unwrap_or_default();
    ids.truncate(seeds.len());
    while ids.len() < seeds.len() { ids.push(next); next += 1; }
    for (index, seed) in seeds.iter_mut().enumerate() {
        ui.push_id(("cluster-seed", ids[index]), |ui| {
            form_text(ui, &format!("Alternate {}", index + 1), &mut seed.host, false, None);
            ui.horizontal(|ui| {
                valid &= form_port(ui, &mut seed.port, ProbeField::Port, generation);
                if ui.button("Remove").clicked() { remove = Some(index); }
            });
        });
    }
    if let Some(index) = remove { seeds.remove(index); ids.remove(index); }
    form_row(ui, "", |ui| {
        if ui.add_enabled(seeds.len() < 7, egui::Button::new("Add alternate seed")).clicked() {
            seeds.push(crate::redis_settings::SentinelSeed { host: String::new(), port: 6379 });
        }
    });
    if !seeds.is_empty() { ui.weak("Connect and Test use the first available seed. All seeds share the credentials and TLS settings below."); }
    ui.ctx().data_mut(|data| data.insert_temp(row_id, (ids, next)));
    valid
}

fn sentinel_form(ui: &mut egui::Ui, config: &mut crate::redis_settings::Sentinel, password: &mut String, revision: &mut u64, generation: u64, pick: &mut Option<ProfileFile>) -> bool {
    form_section(ui, "Sentinel discovery");
    form_text(ui, "Service", &mut config.service, false, None);
    let mut valid = true;
    let mut remove = None;
    let can_remove = config.seeds.len() > 1;
    // Stable row IDs keep partially typed ports attached to their own seed after removal.
    let row_id = ui.make_persistent_id(("sentinel-seed-ids", generation));
    let (mut row_ids, mut next_id) = ui.ctx().data_mut(|data| data.get_temp::<(Vec<u64>, u64)>(row_id)).unwrap_or_default();
    row_ids.truncate(config.seeds.len());
    while row_ids.len() < config.seeds.len() { row_ids.push(next_id); next_id += 1; }
    for (index, seed) in config.seeds.iter_mut().enumerate() {
        ui.push_id(("sentinel-seed", row_ids[index]), |ui| {
            form_text(ui, &format!("Sentinel {}", index + 1), &mut seed.host, false, None);
            ui.horizontal(|ui| {
                valid &= form_port(ui, &mut seed.port, ProbeField::Port, generation);
                if ui.add_enabled(can_remove, egui::Button::new("Remove")).on_hover_text("Remove this Sentinel address").clicked() { remove = Some(index); }
            });
        });
    }
    if let Some(index) = remove { config.seeds.remove(index); row_ids.remove(index); }
    form_row(ui, "", |ui| {
        if ui.add_enabled(config.seeds.len() < 8, egui::Button::new("Add Sentinel")).clicked() {
            config.seeds.push(crate::redis_settings::SentinelSeed { host: String::new(), port: 26379 });
        }
    });
    ui.ctx().data_mut(|data| data.insert_temp(row_id, (row_ids, next_id)));
    form_text(ui, "User", &mut config.username, false, None);
    if form_text(ui, "Password", password, true, None) { *revision = revision.wrapping_add(1); }
    form_row(ui, "TLS", |ui| { redis_tls_picker(ui, &mut config.tls, &mut config.verify_tls); });
    form_path(ui, "CA file", &mut config.root_certificate, ProfileFile::SentinelCa, pick);
    redis_identity_form(ui, &mut config.client_certificate, &mut config.client_key, true, pick);
    valid
}

fn redis_tls_picker(ui: &mut egui::Ui, tls: &mut bool, verify: &mut bool) {
    use crate::redis_settings::TlsMode;
    let mut mode = TlsMode::from_flags(*tls, *verify);
    ui.vertical(|ui| {
        #[cfg(feature = "qa")]
        if ui.ctx().data_mut(|data| data.remove_temp::<bool>(egui::Id::new("tls-preview-open")).unwrap_or(false)) {
            egui::Popup::open_id(ui.ctx(), ui.make_persistent_id(egui::Id::new("redis-tls-mode")).with("popup"));
        }
        egui::ComboBox::from_id_salt("redis-tls-mode").selected_text(mode.label()).show_ui(ui, |ui| {
            for value in [TlsMode::VerifyFull, TlsMode::Require, TlsMode::Disable] {
                ui.selectable_value(&mut mode, value, value.label());
            }
        });
        *tls = mode != TlsMode::Disable;
        *verify = mode != TlsMode::Require;
        if mode == TlsMode::Require {
            ui.label(egui::RichText::new("Encrypted; server identity is not verified.").small().color(ui.visuals().warn_fg_color));
        }
    });
}

fn redis_port_forwards_form(ui: &mut egui::Ui, forwards: &mut Vec<crate::redis_settings::PortForward>, generation: u64) -> bool {
    let mut valid = true;
    egui::CollapsingHeader::new("Local port forwards (optional)").default_open(!forwards.is_empty()).show(ui, |ui| {
        ui.weak("Use the database hostname in Host. Map it to an existing forward on 127.0.0.1 below; TLS still uses the database hostname. Add mappings for discovered Cluster or Sentinel nodes as needed.");
        let row_id = ui.make_persistent_id(("forward-ids", generation));
        let (mut ids, mut next) = ui.ctx().data_mut(|data| data.get_temp::<(Vec<u64>, u64)>(row_id)).unwrap_or_default();
        ids.truncate(forwards.len());
        while ids.len() < forwards.len() { ids.push(next); next += 1; }
        let mut remove = None;
        for (index, forward) in forwards.iter_mut().enumerate() {
            ui.push_id(ids[index], |ui| {
                form_section(ui, &format!("Forward {}", index + 1));
                form_text(ui, "Database host", &mut forward.host, false, None);
                valid &= form_port(ui, &mut forward.port, ProbeField::Port, generation);
                ui.push_id("local", |ui| {
                    valid &= form_port_label(ui, "Local port", &mut forward.local_port, ProbeField::Port, generation);
                });
                form_row(ui, "", |ui| { if ui.button("Remove forward").clicked() { remove = Some(index); } });
            });
        }
        if let Some(index) = remove { forwards.remove(index); ids.remove(index); }
        form_row(ui, "", |ui| {
            if ui.add_enabled(forwards.len() < 16, egui::Button::new("Add port forward")).clicked() {
                forwards.push(crate::redis_settings::PortForward { host: String::new(), port: 6379, local_port: 6379 });
            }
        });
        ui.ctx().data_mut(|data| data.insert_temp(row_id, (ids, next)));
    });
    valid
}

fn redis_identity_form(ui: &mut egui::Ui, certificate: &mut Option<PathBuf>, key: &mut Option<PathBuf>, sentinel: bool, pick: &mut Option<ProfileFile>) {
    egui::CollapsingHeader::new("Client certificate (optional)")
        .default_open(certificate.is_some() || key.is_some())
        .show(ui, |ui| {
        form_path(ui, "Certificate PEM", certificate, if sentinel { ProfileFile::SentinelCertificate } else { ProfileFile::ClientCertificate }, pick);
        form_path(ui, "Private key PEM", key, if sentinel { ProfileFile::SentinelKey } else { ProfileFile::ClientKey }, pick);
        ui.weak("Both files are required. Only paths are saved; private key contents are never stored in the profile.");
    });
}

#[derive(Clone)]
struct PortEdit {
    text: String,
    committed: u16,
}
fn form_port(ui: &mut egui::Ui, port: &mut u16, field: ProbeField, generation: u64) -> bool {
    form_port_label(ui, "Port", port, field, generation)
}
fn form_port_label(ui: &mut egui::Ui, label: &str, port: &mut u16, field: ProbeField, generation: u64) -> bool {
    let id = ui.make_persistent_id(("connection-port-text", format!("{field:?}"), generation));
    let mut edit = ui
        .ctx()
        .data_mut(|data| data.get_temp::<PortEdit>(id))
        .unwrap_or_else(|| PortEdit {
            text: port.to_string(),
            committed: *port,
        });
    if edit.committed != *port {
        edit.text = port.to_string();
        edit.committed = *port;
    }
    ui.scope(|ui| {
        ui.set_max_width(244.0);
        form_text(ui, label, &mut edit.text, false, Some(field));
    });
    let value = edit.text.parse::<u16>().ok().filter(|value| *value != 0);
    if let Some(value) = value {
        *port = value;
        edit.committed = value;
    }
    ui.ctx().data_mut(|data| data.insert_temp(id, edit));
    value.is_some()
}

impl Rustable {
    fn poll_credentials(&mut self) {
        let mut profiles_changed = false;
        while let Some(response) = self
            .connection_manager
            .credentials
            .as_ref()
            .and_then(CredentialWorker::poll)
        {
            let Some(index) = self
                .connection_manager
                .credential_pending
                .iter()
                .position(|pending| pending.token == response.token)
            else {
                continue;
            };
            let pending = self.connection_manager.credential_pending.remove(index);
            let manager = &mut self.connection_manager;
            let credential_label = match pending.purpose { CredentialPurpose::Database => "password", CredentialPurpose::RedisSentinel => "Sentinel password" };
            match pending.kind {
                CredentialKind::Read(revision) => {
                    if pending.generation != manager.generation
                        || revision != manager.password_revision_for(pending.purpose)
                        || !manager.draft.as_ref().is_some_and(|profile| {
                            profile.id == pending.id && remembers(profile, pending.purpose)
                        })
                    {
                        continue;
                    }
                    match response.result {
                        Ok(Some(password)) => {
                            match pending.purpose {
                                CredentialPurpose::Database => {
                                    manager.password = password;
                                    manager.password_revision = manager.password_revision.wrapping_add(1);
                                    manager.saved_password_revision = Some(manager.password_revision);
                                }
                                CredentialPurpose::RedisSentinel => {
                                    manager.sentinel_password = password;
                                    manager.sentinel_password_revision = manager.sentinel_password_revision.wrapping_add(1);
                                    manager.sentinel_saved_password_revision = Some(manager.sentinel_password_revision);
                                }
                            }
                        }
                        Ok(None) => manager.error = Some(
                            format!("Saved {credential_label} was not found. Enter it again to use this connection."),
                        ),
                        Err(error) => {
                            manager.error = Some(format!(
                                "Cannot read the secure credential store: {error}. Enter the {credential_label} for this session."
                            ))
                        }
                    }
                }
                CredentialKind::Write | CredentialKind::Delete => {
                    if manager.credential_latest.get(&(pending.id, pending.purpose)) != Some(&pending.token) {
                        continue;
                    }
                    if let Err(error) = response.result {
                        manager.saved_feedback = None;
                        if matches!(pending.kind, CredentialKind::Write) {
                            if let Some(profile) = self
                                .prefs
                                .saved_connections
                                .profiles
                                .iter_mut()
                                .find(|profile| profile.id == pending.id)
                            {
                                set_remember(profile, pending.purpose, false);
                                profiles_changed = true;
                            }
                            if let Some(draft) = &mut manager.draft
                                && draft.id == pending.id
                                && pending.generation == manager.generation
                            {
                                set_remember(draft, pending.purpose, false);
                                match pending.purpose { CredentialPurpose::Database => manager.saved_password_revision = None, CredentialPurpose::RedisSentinel => manager.sentinel_saved_password_revision = None }
                            }
                            manager.error = Some(format!(
                                "The {credential_label} remains session-only; the secure store could not save it: {error}"
                            ));
                        } else {
                            manager.credential_delete_retry.insert((pending.id, pending.purpose));
                            manager.error = Some(format!(
                                "The secure store could not remove the saved {credential_label}: {error}. The credential may still remain in the system credential store."
                            ));
                        }
                    } else if matches!(pending.kind, CredentialKind::Delete) {
                        manager.credential_delete_retry.remove(&(pending.id, pending.purpose));
                    }
                }
            }
        }
        if profiles_changed {
            self.profiles_changed();
        }
    }

    pub(super) fn connections_window(&mut self, ctx: &egui::Context) {
        if !self.connections {
            return;
        }
        if self.child_window {
            self.connections = false;
            self.manager_requested = true;
            return;
        }
        // Browser workspaces share their canvas with the manager. Returning must
        // preserve the live database, tabs, and any connection form draft.
        let can_return = cfg!(target_arch = "wasm32") && self.has_connection();
        if can_return && self.connection_manager.new_connection.is_none()
            && !egui::Popup::is_any_open(ctx) && !ctx.wants_keyboard_input()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.connections = false;
            return;
        }
        self.poll_credentials();
        if !self.connection_manager.credential_pending.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(mut dialog) = self.connection_manager.tableplus_import.take() {
            match dialog.show(ctx, &self.prefs.saved_connections) {
                Some(crate::tableplus_import::Decision::Cancel) => {}
                Some(crate::tableplus_import::Decision::Import) => {
                    match dialog.apply(&mut self.prefs.saved_connections) {
                        Ok((credentials, count)) => {
                            self.profiles_changed();
                            self.connection_manager.import_notice = Some(format!("Imported {count} connections. Review their settings before connecting."));
                            for (id, password) in credentials {
                                self.connection_manager.queue_credential(id, CredentialOperation::Write(password.to_string()));
                            }
                        }
                        Err(error) => self.connection_manager.error = Some(error),
                    }
                }
                None => self.connection_manager.tableplus_import = Some(dialog),
            }
        }
        self.connection_manager.poll_probe();
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new("connection-probe-status"),
                self.connection_manager.probe_status.clone(),
            )
        });
        let mut action = None;
        let mut keyboard_selection = None;
        let mut keyboard_connect = false;
        let mut pick = None;
        let mut test = false;
        let mut cancel_test = false;
        let mut ports_valid = true;
        let panel = egui::CentralPanel::default()
            .show(ctx, |ui| {
                // Fill the window like an IDE; the list keeps its width and the details pane grows.
                let content = ui.available_rect_before_wrap();
                ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
                ui.spacing_mut().button_padding = egui::vec2(10.0, 5.0);
                ui.visuals_mut().widgets.inactive.corner_radius = egui::CornerRadius::same(8);
                ui.visuals_mut().widgets.hovered.corner_radius = egui::CornerRadius::same(8);
                ui.visuals_mut().widgets.active.corner_radius = egui::CornerRadius::same(8);
                    if let Some(id) = self.connection_search_navigation(ctx) {
                        action = Some(Action::Select(id));
                        keyboard_selection = Some(id);
                    }
                    if keyboard_selection.is_none()
                        && self.connection_manager.pending_delete.is_none()
                        && ctx.memory(|m| m.has_focus(egui::Id::new("connection-search")))
                        && !egui::Popup::is_any_open(ctx)
                        && ctx.input_mut(|input| input.modifiers.is_none()
                            && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                        let manager = &self.connection_manager;
                        keyboard_connect = manager.draft.as_ref().is_some_and(|draft| {
                            self.prefs.saved_connections.matching_profiles(&manager.search).contains(&draft.id)
                                && (!manager.search.trim().is_empty() || !manager.collapsed_groups.contains(&draft.group))
                        });
                    }
                let show_toolbar = can_return || cfg!(any(target_arch = "wasm32", feature = "qa"));
                let show_header = show_toolbar || self.connection_manager.import_notice.is_some();
                if let Some(notice) = &self.connection_manager.import_notice { ui.label(notice); }
                if show_toolbar {
                ui.horizontal(|ui| {
                    if can_return && ui.button("Back to database").clicked() {
                        self.connections = false;
                    }
                    #[cfg(any(target_arch = "wasm32", feature = "qa"))]
                    if ui.add_enabled(self.pending.is_none(), egui::Button::new("Studio demo")).clicked() {
                        #[cfg(not(target_arch = "wasm32"))]
                        self.window_requests.push(crate::session_windows::WindowRequest { title: "Studio demo".into(), recover_sql: false, identity: None, connection: crate::session_windows::WindowConnection::Demo });
                        #[cfg(target_arch = "wasm32")]
                        { self.redis_demo_active = false; self.connections = false; }

                    }
                    #[cfg(target_arch = "wasm32")]
                    if ui.add_enabled(self.pending.is_none(), egui::Button::new("Redis demo")).clicked() {
                        if self.redis_workspace.is_none() {
                            self.redis_workspace = Some(crate::redis_workspace::Workspace::new(Default::default(), String::new(), ctx.clone()));
                        }
                        self.redis_demo_active = true;
                        self.connections = false;
                    }
                });
                }
                if show_header { ui.separator(); }
                if self.prefs.saved_connections.profiles.is_empty()
                    && self.prefs.saved_connections.groups.is_empty()
                    && self.connection_manager.draft.is_none() {
                    ui.add_space((ui.available_height() * 0.16).clamp(24.0, 120.0));
                    ui.vertical_centered(|ui| {
                        ui.heading("Welcome to Rustable");
                        ui.add_space(8.0);
                        ui.weak("Choose a database to create your first connection.");
                        ui.add_space(24.0);
                        let width = 572.0_f32.min(ui.available_width());
                        ui.allocate_ui_with_layout(egui::vec2(width, 110.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                for engine in crate::icons::DatabaseEngine::ALL {
                                    if engine.tile(ui, false).clicked() {
                                        use crate::icons::DatabaseEngine;
                                        action = Some(match engine {
                                            DatabaseEngine::Postgres => Action::New(true),
                                            DatabaseEngine::Sqlite => Action::New(false),
                                            DatabaseEngine::Mysql => Action::NewMysql(false),
                                            DatabaseEngine::MariaDb => Action::NewMysql(true),
                                            DatabaseEngine::Redis => Action::NewRedis,
                                        });
                                    }
                                }
                            });
                        });
                        ui.add_space(24.0);
                        #[cfg(not(target_arch = "wasm32"))]
                        ui.menu_button("Import existing connections…", |ui| {
                            if ui.button("From TablePro…").clicked() {
                                self.connection_manager.tableplus_import = Some(crate::tableplus_import::Dialog::pick_source(ctx.clone(), true)); ui.close();
                            }
                            if ui.button("From TablePlus…").clicked() {
                                self.connection_manager.tableplus_import = Some(crate::tableplus_import::Dialog::pick(ctx.clone())); ui.close();
                            }
                        });
                        ui.add_space(8.0);
                        if ui.button("New group").clicked() { action = Some(Action::AddGroup); }
                        #[cfg(unix)]
                        { ui.add_space(8.0); self.matrix_connection_button(ui); }
                    });
                    return;
                }
                ui.horizontal_top(|ui| {
                    let list_width = (ui.available_width() * 0.33).clamp(240.0, 320.0);
                    ui.allocate_ui_with_layout(egui::vec2(list_width, ui.available_height()), egui::Layout::top_down(egui::Align::Min), |ui| {
                    // Reserve the split even when filtering leaves no rows to fill it.
                    ui.set_width(list_width);
                    connection_search(ui, &mut self.connection_manager.search);
                    ui.add_space(6.0);
                    let filtering = !self.connection_manager.search.trim().is_empty();
                    let visible: std::collections::HashSet<_> = self.prefs.saved_connections.matching_profiles(&self.connection_manager.search).into_iter().collect();
                    if filtering { ui.small("Clear search to reorder connections or groups."); }
                    let footer_height = 44.0;
                    #[cfg(unix)]
                    let footer_height = footer_height + if self.matrix_connector_available() { crate::controls::BUTTON_HEIGHT + 8.0 } else { 0.0 };
                    egui::ScrollArea::vertical().id_salt("saved-connection-list").auto_shrink([false, false]).max_height((ui.available_height() - footer_height).max(0.0)).show(ui, |ui| {
                        let groups: Vec<_> = std::iter::once((None, "Ungrouped".to_owned()))
                            .chain(self.prefs.saved_connections.groups.iter().map(|group| (Some(group.id), group.name.clone()))).collect();
                        if visible.is_empty() && filtering { ui.weak("No matching connections."); }
                        if self.prefs.saved_connections.profiles.is_empty() && !filtering {
                            ui.add_space(18.0);
                            ui.heading("Your connections");
                            ui.weak("Use + to add a database connection.");
                            ui.add_space(12.0);
                        }
                        for (group_index, (group_id, name)) in groups.into_iter().enumerate() {
                            if group_id.is_none() && !self.prefs.saved_connections.in_group(None).any(|_| true) { continue; }
                            if filtering && !name.to_lowercase().contains(&self.connection_manager.search.trim().to_lowercase())
                                && !self.prefs.saved_connections.in_group(group_id).any(|profile| visible.contains(&profile.id)) { continue; }
                            let collapsed = self.connection_manager.collapsed_groups.contains(&group_id) && !filtering;

                            let editing = self.connection_manager.rename_group.as_ref().is_some_and(|(id, _)| Some(*id) == group_id);
                            let group_selected = self.connection_manager.selection == Some(ListSelection::Group(group_id));
                            let frame = egui::Frame::new()
                                .fill(if group_selected { ui.visuals().selection.bg_fill } else { Color32::TRANSPARENT })
                                .corner_radius(8.0)
                                .inner_margin(egui::Margin { left: 48, right: 8, top: 8, bottom: 8 });
                            let header = frame.show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                let foreground = connection_title_color(ui, group_selected);
                                ui.visuals_mut().override_text_color = Some(foreground);
                                if editing {
                                    let (id, value) = self.connection_manager.rename_group.as_mut().unwrap();
                                    let response = ui.add(TextEdit::singleline(value).id(egui::Id::new(("rename-connection-group", id.0))).desired_width(ui.available_width()));
                                    if self.connection_manager.focus_group_name {
                                        self.connection_manager.focus_group_name = false;
                                        response.request_focus();
                                        response.scroll_to_me(Some(egui::Align::Center));
                                        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), response.id) {
                                            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(value.chars().count()))));
                                            state.store(ui.ctx(), response.id);
                                        }
                                    }
                                    let escape = ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                                    let enter = ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                                    if escape { self.connection_manager.rename_group = None; response.surrender_focus(); }
                                    else if enter || response.lost_focus() {
                                        action = Some(Action::RenameGroup(*id, value.clone()));
                                    }
                                    response
                                } else if let Some(id) = group_id.filter(|_| !filtering) {
                                    ui.dnd_drag_source(egui::Id::new(("connection-group", id.0)), Drag::Group(id), |ui| ui.label(RichText::new(&name).font(egui::FontId::new(14.0, egui::TextStyle::Heading.resolve(ui.style()).family)))).response
                                } else { ui.label(RichText::new(&name).font(egui::FontId::new(14.0, egui::TextStyle::Heading.resolve(ui.style()).family))) }

                            });
                            if header.response.contains_pointer() && egui::DragAndDrop::has_payload_of_type::<Drag>(ui.ctx()) {
                                ui.painter().rect_stroke(header.response.rect, 4.0, ui.visuals().selection.stroke, egui::StrokeKind::Inside);
                            }
                            let dropped = header.response.dnd_release_payload::<Drag>();
                            if let Some(dropped) = dropped.filter(|_| !filtering) {
                                match *dropped {
                                    Drag::Profile(id) => action = Some(Action::Move(id, group_id, usize::MAX)),
                                    Drag::Group(id) => action = Some(Action::MoveGroup(id, group_index.saturating_sub(1))),
                                }
                            }
                            crate::icons::paint(ui.painter(), egui::pos2(header.response.rect.left() + 10.0, header.response.rect.center().y), if collapsed { "chevron-right" } else { "chevron-down" }, 14.0, ui.visuals().weak_text_color());
                            crate::icons::paint(ui.painter(), egui::pos2(header.response.rect.left() + 32.0, header.response.rect.center().y), "folder", 20.0, if group_selected { ui.visuals().selection.stroke.color } else { ui.visuals().weak_text_color() });
                            if !editing {
                            let heading_response = header.inner.interact(egui::Sense::click()) | header.response.interact(egui::Sense::click());
                            if heading_response.clicked() || heading_response.secondary_clicked() {
                                heading_response.request_focus();
                                self.connection_manager.selection = Some(ListSelection::Group(group_id));
                            }
                            let disclosure_clicked = heading_response.clicked() && heading_response.interact_pointer_pos()
                                .is_some_and(|pos| pos.x < header.response.rect.left() + 22.0);
                            if !filtering && (disclosure_clicked || heading_response.double_clicked()) {
                                if collapsed { self.connection_manager.collapsed_groups.remove(&group_id); } else { self.connection_manager.collapsed_groups.insert(group_id); }
                            }
                            if let Some(id) = group_id {
                                connection_menu(&heading_response, heading_response.has_focus()).show(|ui| {
                                    ui.add_enabled_ui(!filtering, |ui| {
                                        let index = group_index.saturating_sub(1);
                                        if connection_menu_action(ui, index > 0, "Move up").clicked() { action = Some(Action::MoveGroup(id, index - 1)); ui.close(); }
                                        if connection_menu_action(ui, index + 1 < self.prefs.saved_connections.groups.len(), "Move down").clicked() { action = Some(Action::MoveGroup(id, index + 1)); ui.close(); }
                                    });
                                    ui.separator();
                                    if connection_menu_action(ui, true, "Rename group").clicked() { self.connection_manager.rename_group = Some((id, name.clone())); self.connection_manager.focus_group_name = true; ui.close(); }
                                    if ui.button("Delete group · keep connections").clicked() { action = Some(Action::DeleteGroup(id)); ui.close(); }
                                });
                            }
                            }
                            if collapsed { continue; }
                            egui::Frame::new()
                                .inner_margin(egui::Margin { left: 24, right: 0, top: 0, bottom: 0 })
                                .show(ui, |ui| {
                            for (index, profile) in self.prefs.saved_connections.in_group(group_id).enumerate() {
                                if !visible.contains(&profile.id) { continue; }
                                let selected = self.connection_manager.selection
                                    .or_else(|| self.connection_manager.draft.as_ref().map(|draft| ListSelection::Profile(draft.id)))
                                    == Some(ListSelection::Profile(profile.id));
                                let render_row = |ui: &mut egui::Ui| connection_row(ui, profile, selected);
                                let response = if filtering { ui.scope(render_row) } else { ui.dnd_drag_source(egui::Id::new(("saved-connection", profile.id.0)), Drag::Profile(profile.id), render_row) };
                                let row_response = response.response.interact(egui::Sense::click()) | response.inner.clone();
                                if response.inner.clicked() || row_response.clicked() { row_response.request_focus(); action = Some(Action::Select(profile.id)); }
                                if row_response.double_clicked() {
                                    if selected && self.connection_manager.draft.as_ref().is_some_and(|draft| draft.id == profile.id) {
                                        keyboard_connect = true;
                                    } else if self.pending.is_none() {
                                        // Both native clicks can arrive before selection is rendered.
                                        action = Some(Action::SelectAndOpen(profile.id));
                                    }
                                }
                                if row_response.secondary_clicked() {
                                    row_response.request_focus();
                                    self.connection_manager.selection = Some(ListSelection::Profile(profile.id));
                                }
                                if !filtering && let Some(dropped) = response.response.dnd_release_payload::<Drag>()
                                    && let Drag::Profile(id) = *dropped {
                                    let after = ui.input(|input| input.pointer.interact_pos()).is_some_and(|pos| pos.y > response.response.rect.center().y);
                                    let old = self.prefs.saved_connections.in_group(group_id).position(|profile| profile.id == id);
                                    let mut target = index + usize::from(after);
                                    if old.is_some_and(|old| old < target) { target = target.saturating_sub(1); }
                                    action = Some(Action::Move(id, group_id, target));
                                }
                                if self.connection_manager.scroll_to_profile == Some(profile.id) {
                                    row_response.scroll_to_me(Some(egui::Align::Center));
                                    self.connection_manager.scroll_to_profile = None;
                                }
                                let keyboard_menu = row_response.has_focus() || (selected && ctx.memory(|m| m.has_focus(egui::Id::new("connection-search"))));
                                connection_menu(&row_response, keyboard_menu).show(|ui| {
                                    ui.add_enabled_ui(!filtering, |ui| {
                                        if connection_menu_action(ui, index > 0, "Move up").clicked() { action = Some(Action::Move(profile.id, group_id, index - 1)); ui.close(); }
                                        if connection_menu_action(ui, index + 1 < self.prefs.saved_connections.in_group(group_id).count(), "Move down").clicked() { action = Some(Action::Move(profile.id, group_id, index + 1)); ui.close(); }
                                        let destinations = group_id.is_some() || !self.prefs.saved_connections.groups.is_empty();
                                        let move_button = connection_menu_action(ui, destinations, "Move to group ⏵");
                                        if move_button.clicked() && move_button.has_focus() {
                                            ui.ctx().data_mut(|data| data.insert_temp(egui::Id::new("connection-destination-needs-focus"), true));
                                        }
                                        egui::containers::menu::SubMenu::default().show(ui, &move_button, |ui| {
                                            if connection_destination_action(ui, group_id.is_some(), "Ungrouped").clicked() { action = Some(Action::Move(profile.id, None, usize::MAX)); ui.close(); }
                                            for group in &self.prefs.saved_connections.groups {
                                                ui.push_id(group.id, |ui| {
                                                    if connection_destination_action(ui, group_id != Some(group.id), &group.name).clicked() { action = Some(Action::Move(profile.id, Some(group.id), usize::MAX)); ui.close(); }
                                                });
                                            }
                                        });
                                    });
                                    ui.separator();
                                    if connection_menu_action(ui, true, "Duplicate").clicked() { action = Some(Action::Duplicate(profile.id)); ui.close(); }
                                    if ui.button("Remove saved connection").clicked() { action = Some(Action::RequestDelete(profile.id)); ui.close(); }
                                });
                            }
                            });
                            ui.add_space(6.0);
                        }
                    });
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                    if ui.button("+ New").on_hover_text("New connection").clicked() {
                        if self.connection_manager.dirty(&self.prefs.saved_connections) {
                            self.connection_manager.error = Some("Save or discard the connection form before adding another.".into());
                        } else {
                            self.connection_manager.new_connection = Some(crate::icons::DatabaseEngine::Postgres);
                        }
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    ui.menu_button("Import…", |ui| {
                        if ui.button("From TablePro…").clicked() {
                            self.connection_manager.tableplus_import = Some(crate::tableplus_import::Dialog::pick_source(ctx.clone(), true));
                            ui.close();
                        }
                        if ui.button("From TablePlus…").clicked() {
                            self.connection_manager.tableplus_import = Some(crate::tableplus_import::Dialog::pick(ctx.clone()));
                            ui.close();
                        }
                    });
                    if ui.button("New group").clicked() { action = Some(Action::AddGroup); }
                    });
                    #[cfg(unix)]
                    if self.matrix_connector_available() { ui.add_space(4.0); self.matrix_connection_button(ui); }
                    });
                    ui.separator();
                    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), ui.available_height()), egui::Layout::top_down(egui::Align::Min), |ui| {
                    let Some(draft) = &mut self.connection_manager.draft else {
                        ui.add_space((ui.available_height() * 0.25).min(160.0));
                        ui.vertical_centered(|ui| {
                            ui.heading("Select a connection");
                            ui.add_space(8.0);
                            ui.weak("Choose a connection on the left to view its settings.");
                            ui.add_space(16.0);
                            if ui.button("New connection").clicked() {
                                self.connection_manager.new_connection = Some(crate::icons::DatabaseEngine::Postgres);
                            }
                        });
                        return;
                    };
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
                    ui.spacing_mut().scroll.floating = false;
                    ui.spacing_mut().scroll.bar_inner_margin = 8.0;
                    ui.spacing_mut().interact_size.y = 28.0;
                    ui.visuals_mut().widgets.inactive.corner_radius = egui::CornerRadius::same(6);
                    ui.visuals_mut().widgets.hovered.corner_radius = egui::CornerRadius::same(6);
                    let form_height = (ui.available_height() - 86.0).max(120.0);
                    let form = egui::ScrollArea::vertical().id_salt("connection-form").max_height(form_height).auto_shrink([false, true]).show(ui, |ui| {
                        let title = match draft.connection { ConnectionKind::SQLite { .. } => "SQLite Connection", ConnectionKind::Postgres(_) => "PostgreSQL Connection", ConnectionKind::Mysql(_) => "MySQL Connection", ConnectionKind::MariaDb(_) => "MariaDB Connection", ConnectionKind::Redis(_) => "Redis Connection" };
                        ui.horizontal(|ui| {
                            use crate::icons::DatabaseEngine;
                            let engine = match draft.connection {
                                ConnectionKind::SQLite { .. } => DatabaseEngine::Sqlite, ConnectionKind::Postgres(_) => DatabaseEngine::Postgres,
                                ConnectionKind::Redis(_) => DatabaseEngine::Redis,
                                ConnectionKind::Mysql(_) => DatabaseEngine::Mysql, ConnectionKind::MariaDb(_) => DatabaseEngine::MariaDb,
                            };
                            egui::Frame::new().fill(Color32::from_rgb(244, 241, 234)).corner_radius(7).inner_margin(4).show(ui, |ui| {
                                ui.add(engine.image().fit_to_exact_size(egui::vec2(24.0, 24.0)));
                            });
                            ui.heading(title);
                        });
                        ui.add_space(8.0);
                        form_card(ui).show(ui, |ui| {
                        form_text(ui, "Name", &mut draft.name, false, None);
                        form_row(ui, "Group", |ui| {
                            egui::ComboBox::from_id_salt("profile-group").width(ui.available_width()).selected_text(draft.group.and_then(|id| self.prefs.saved_connections.groups.iter().find(|group| group.id == id)).map_or("Ungrouped", |group| group.name.as_str())).show_ui(ui, |ui| {
                                ui.selectable_value(&mut draft.group, None, "Ungrouped");
                                for group in &self.prefs.saved_connections.groups { ui.selectable_value(&mut draft.group, Some(group.id), &group.name); }
                            });
                        });
                        form_row(ui, "Environment", |ui| {
                            egui::ComboBox::from_id_salt("connection-environment").width((ui.available_width() - ui.spacing().interact_size.x - ui.spacing().item_spacing.x).max(80.0)).selected_text(&draft.environment).show_ui(ui, |ui| {
                                for name in ["Local", "Development", "Testing", "Staging", "Production"] { ui.selectable_value(&mut draft.environment, name.to_owned(), name); }
                            });
                            ui.color_edit_button_srgb(&mut draft.color).on_hover_text("Connection color");
                        });
                        });
                        ui.add_space(8.0);
                        form_card(ui).show(ui, |ui| {
                        form_section(ui, "Database");
                        match &mut draft.connection {
                            ConnectionKind::Redis(config) => {
                                ui.weak("Redis · key browser and command editor · desktop only");
                                let mut deployment = if config.sentinel.is_some() { 2 } else { u8::from(config.cluster) };
                                form_row(ui, "Deployment", |ui| {
                                    egui::ComboBox::from_id_salt("redis-deployment").width(ui.available_width()).selected_text(["Standalone", "Cluster", "Sentinel"][deployment as usize]).show_ui(ui, |ui| {
                                        ui.selectable_value(&mut deployment, 0, "Standalone");
                                        ui.selectable_value(&mut deployment, 1, "Cluster");
                                        ui.selectable_value(&mut deployment, 2, "Sentinel");
                                    });
                                });
                                config.cluster = deployment == 1;
                                if deployment == 2 {
                                    let sentinel = config.sentinel.get_or_insert_with(Default::default);
                                    ports_valid &= ui.push_id("sentinel-discovery", |ui| sentinel_form(ui, sentinel, &mut self.connection_manager.sentinel_password, &mut self.connection_manager.sentinel_password_revision, self.connection_manager.generation, &mut pick)).inner;
                                    form_section(ui, "Primary database");
                                    ui.weak("Connects to the primary discovered by Sentinel.");
                                } else {
                                    config.sentinel = None;
                                    if config.cluster { config.database = 0; ui.weak("Scans all primary nodes. Atomic multi-key operations require matching hash slots."); }
                                    form_text(ui, "Host", &mut config.host, false, Some(ProbeField::Host));
                                    ports_valid &= form_port(ui, &mut config.port, ProbeField::Port, self.connection_manager.generation);
                                    if config.cluster { ports_valid &= cluster_seeds_form(ui, &mut config.cluster_seeds, self.connection_manager.generation); }
                                }
                                status_row(ui, "Database", Some(ProbeField::Database), |ui| { ui.add_enabled_ui(!config.cluster, |ui| {ui.add_sized([92.0, 28.0], egui::DragValue::new(&mut config.database).range(0..=u32::MAX));}); });
                                form_text(ui, "User", &mut config.username, false, Some(ProbeField::User));
                                if form_text(ui, "Password", &mut self.connection_manager.password, true, Some(ProbeField::Password)) { self.connection_manager.password_revision = self.connection_manager.password_revision.wrapping_add(1); }
                                status_row(ui, "TLS", Some(ProbeField::Tls), |ui| { redis_tls_picker(ui, &mut config.tls, &mut config.verify_tls); });
                                form_path(ui, "CA file", &mut config.root_certificate, ProfileFile::Ca, &mut pick);
                                redis_identity_form(ui, &mut config.client_certificate, &mut config.client_key, false, &mut pick);
                                ports_valid &= redis_port_forwards_form(ui, &mut config.port_forwards, self.connection_manager.generation);
                                ports_valid &= ssh_form(ui, &mut config.ssh, self.connection_manager.generation, &mut pick);
                                form_row(ui, "Connect timeout", |ui| { let mut seconds = config.connect_timeout.as_secs_f64(); if ui.add_sized([92.0, 28.0], egui::DragValue::new(&mut seconds).range(0.1..=300.0).speed(0.1).suffix(" s")).changed() { config.connect_timeout = std::time::Duration::from_secs_f64(seconds); } });
                                form_row(ui, "Read timeout", |ui| { let mut seconds = config.read_timeout.as_secs_f64(); if ui.add_sized([92.0, 28.0], egui::DragValue::new(&mut seconds).range(0.1..=300.0).speed(0.1).suffix(" s")).changed() { config.read_timeout = std::time::Duration::from_secs_f64(seconds); } });
                            }

                            ConnectionKind::SQLite { path } => {
                                status_row(ui, "SQLite file", Some(ProbeField::File), |ui| {
                                    ui.add(egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy()).truncate()).on_hover_text(path.display().to_string());
                                });
                                form_row(ui, "", |ui| { if ui.button("Choose file…").clicked() { pick = Some(ProfileFile::Sqlite); } });
                            }
                            ConnectionKind::Mysql(config) | ConnectionKind::MariaDb(config) => {
                                ui.weak("Experimental · SQL, browsing, exports, CSV import and reviewed table editing available.");
                                form_text(ui, "Host", &mut config.host, false, Some(ProbeField::Host));
                                ports_valid &= form_port(ui, &mut config.port, ProbeField::Port, self.connection_manager.generation);
                                form_text(ui, "Database", &mut config.database, false, Some(ProbeField::Database));
                                form_text(ui, "User", &mut config.user, false, Some(ProbeField::User));
                                if form_text(ui, "Password", &mut self.connection_manager.password, true, Some(ProbeField::Password)) { self.connection_manager.password_revision = self.connection_manager.password_revision.wrapping_add(1); }
                                status_row(ui, "TLS", Some(ProbeField::Tls), |ui| {
                                    egui::ComboBox::from_id_salt("mysql-tls").selected_text(if config.tls { "Verify full" } else { "Disabled" }).show_ui(ui, |ui| {
                                        ui.selectable_value(&mut config.tls, true, "Verify full");
                                        ui.selectable_value(&mut config.tls, false, "Disabled (unencrypted)");
                                    });
                                });
                                form_path(ui, "CA file", &mut config.root_certificate, ProfileFile::Ca, &mut pick);
                                for (label, timeout) in [("Connect timeout", &mut config.connect_timeout), ("Read timeout", &mut config.read_timeout)] {
                                    form_row(ui, label, |ui| {
                                        let mut seconds = timeout.as_secs_f64();
                                        if ui.add_sized([92.0, 28.0], egui::DragValue::new(&mut seconds).range(0.1..=3600.0).speed(0.1).suffix(" s")).changed() {
                                            *timeout = std::time::Duration::from_secs_f64(seconds);
                                        }
                                    });
                                }
                                ports_valid &= ssh_form(ui, &mut config.ssh, self.connection_manager.generation, &mut pick);
                            }
                            ConnectionKind::Postgres(config) => {
                                if ui.available_width() >= 500.0 {
                                    ui.horizontal(|ui| {
                                        let host_width = ui.available_width() - 252.0;
                                        ui.allocate_ui_with_layout(egui::vec2(host_width, 28.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                                            form_text(ui, "Host", &mut config.host, false, Some(ProbeField::Host));
                                        });
                                        ports_valid &= form_port(ui, &mut config.port, ProbeField::Port, self.connection_manager.generation);
                                    });
                                } else {
                                    form_text(ui, "Host", &mut config.host, false, Some(ProbeField::Host));
                                    ports_valid &= form_port(ui, &mut config.port, ProbeField::Port, self.connection_manager.generation);
                                }
                                form_text(ui, "Database", &mut config.database, false, Some(ProbeField::Database));
                                form_text(ui, "User", &mut config.user, false, Some(ProbeField::User));
                                if form_text(ui, "Password", &mut self.connection_manager.password, true, Some(ProbeField::Password)) { self.connection_manager.password_revision = self.connection_manager.password_revision.wrapping_add(1); }
                                form_section(ui, "Security");
                                status_row(ui, "TLS", Some(ProbeField::Tls), |ui| {
                                    #[cfg(feature = "qa")]
                                    if ui.ctx().data_mut(|data| data.remove_temp::<bool>(egui::Id::new("tls-preview-open")).unwrap_or(false)) {
                                        egui::Popup::open_id(ui.ctx(), ui.make_persistent_id(egui::Id::new("profile-tls")).with("popup"));
                                    }
                                    egui::ComboBox::from_id_salt("profile-tls").height(340.0).width(ui.available_width()).selected_text(config.tls.label()).show_ui(ui, |ui| {
                                        for mode in crate::connection::PostgresTlsMode::ALL {
                                            let selected = config.tls == mode;
                                            let mut text = egui::text::LayoutJob::default();
                                            let color = if selected { ui.visuals().selection.stroke.color } else { ui.visuals().text_color() };
                                            text.append(mode.label(), 0.0, egui::TextFormat {
                                                font_id: egui::TextStyle::Body.resolve(ui.style()), color, ..Default::default()
                                            });
                                            text.append(&format!("\n{}", mode.description()), 0.0, egui::TextFormat {
                                                font_id: egui::TextStyle::Small.resolve(ui.style()),
                                                color: if selected { color.gamma_multiply(0.8) } else { ui.visuals().weak_text_color() },
                                                ..Default::default()
                                            });
                                            // Bound the mixed-size layout to the popup's content width.
                                            text.wrap.max_width = (ui.available_width() - 2.0 * ui.spacing().button_padding.x).max(1.0);
                                            let text = ui.fonts_mut(|fonts| fonts.layout_job(text));
                                            if ui.add(egui::Button::selectable(selected, text).wrap().min_size(egui::vec2(ui.available_width(), 0.0))).clicked() {
                                                config.tls = mode;
                                                ui.close();
                                            }
                                        }
                                    });
                                });
                                ui.label(egui::RichText::new(config.tls.description()).small());
                                ports_valid &= ssh_form(ui, &mut config.ssh, self.connection_manager.generation, &mut pick);
                            }
                        }
                        });
                    });
                    #[cfg(test)]
                    ctx.data_mut(|data| data.insert_temp(egui::Id::new("connection-form-geometry"), (form.content_size, form.inner_rect)));
                    #[cfg(not(test))]
                    let _ = form;
                    ui.separator();
                    if let Some(message) = &self.connection_manager.probe_message {
                        ui.add(egui::Label::new(RichText::new(message).small()).truncate()).on_hover_text(message);
                    }
                    let has_changes = self.prefs.saved_connections.profile(draft.id) != Some(draft)
                        || self.connection_manager.saved_password_revision != Some(self.connection_manager.password_revision)
                        || self.connection_manager.sentinel_saved_password_revision != Some(self.connection_manager.sentinel_password_revision);
                    let valid = draft.validate().is_ok() && ports_valid;
                    if !ports_valid { ui.colored_label(ui.visuals().error_fg_color, "Port must be between 1 and 65535."); }
                    let password_loading = self.connection_manager.credential_pending.iter().any(|pending| pending.generation == self.connection_manager.generation && matches!(pending.kind, CredentialKind::Read(revision) if revision == match pending.purpose { CredentialPurpose::Database => self.connection_manager.password_revision, CredentialPurpose::RedisSentinel => self.connection_manager.sentinel_password_revision }));
                    if password_loading { ui.weak("Reading saved password…"); }
                    ui.horizontal(|ui| {
                        if ui.button("Discard").clicked() { action = Some(Action::Discard); }
                        if self.connection_manager.saved_feedback.as_ref().is_some_and(|(saved, revision)| saved == draft && *revision == self.connection_manager.password_revision && self.connection_manager.sentinel_saved_feedback_revision == Some(self.connection_manager.sentinel_password_revision)) {
                            let credentials_pending = self.connection_manager.credential_pending.iter().any(|pending| pending.id == draft.id && !matches!(pending.kind, CredentialKind::Read(_)));
                            ui.label(RichText::new(if credentials_pending { "Connection saved · updating password…" } else { "Connection saved" }).color(ui.visuals().hyperlink_color));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let can_connect = valid && !password_loading && self.pending.is_none();
                        if ui.add_enabled(can_connect, crate::controls::primary_button(ui, "Connect"))
                            .on_hover_text("Save and open connection · Enter from connection search").clicked()
                            || (can_connect && keyboard_connect) { action = Some(Action::Save(true)); }
                        if self.connection_manager.probe.is_some() {
                            if ui.button("Cancel test").clicked() { cancel_test = true; }
                        } else if ui.add_enabled(valid && !password_loading, egui::Button::new("Test")).clicked() { test = true; }
                        if ui.add_enabled(valid && !password_loading && has_changes, egui::Button::new("Save")).clicked() { action = Some(Action::Save(false)); }
                        });
                    });
                    });
                });
                });
            });
        #[cfg(test)]
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new("connection-manager-geometry"),
                panel.response.rect,
            )
        });
        #[cfg(not(test))]
        let _ = panel;
        if let Some(mut engine) = self.connection_manager.new_connection {
            let mut create = false;
            let mut cancel = false;
            let picker = egui::Modal::new(egui::Id::new("new-connection-picker")).show(ctx, |ui| {
                ui.set_width(572.0);
                ui.heading("New connection");
                ui.weak("Choose your database");
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for candidate in crate::icons::DatabaseEngine::ALL {
                        let tile = candidate.tile(ui, engine == candidate);
                        if tile.clicked() || tile.double_clicked() { engine = candidate; }
                        create |= tile.double_clicked();
                    }
                });
                ui.add_space(12.0);
                ui.label(engine.description());
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    cancel = ui.button("Cancel").clicked();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        create |= ui.button("Create connection").clicked();
                    });
                });
            });
            self.connection_manager.new_connection = if cancel || create || picker.should_close() { None } else { Some(engine) };
            if create {
                use crate::icons::DatabaseEngine;
                action = Some(match engine {
                    DatabaseEngine::Postgres => Action::New(true), DatabaseEngine::Sqlite => Action::New(false),
                    DatabaseEngine::Redis => Action::NewRedis,
                    DatabaseEngine::Mysql => Action::NewMysql(false), DatabaseEngine::MariaDb => Action::NewMysql(true),
                });
            }
        }
        // Typing or changing transport invalidates highlights immediately and cancels the old worker.
        self.connection_manager.poll_probe();
        if !ports_valid {
            self.connection_manager.invalidate_probe();
        }
        if cancel_test {
            self.connection_manager.invalidate_probe();
        }
        if test {
            self.connection_manager.start_probe(ctx);
        }
        #[cfg(target_arch = "wasm32")]
        if pick.is_some() { self.error = Some("Connection file selection requires the desktop app.".into()); }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(field) = pick {
            let generation = self.connection_manager.generation;
            let tx = self.files_tx.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let dialog = rfd::FileDialog::new();
                let dialog = match field {
                    ProfileFile::Sqlite => dialog.add_filter("SQLite database", &["db", "sqlite", "sqlite3"]),
                    ProfileFile::SshKey => dialog,
                    ProfileFile::ClientKey | ProfileFile::SentinelKey => dialog.set_title("Choose private key").add_filter("Private key", &["pem", "key"]),
                    _ => dialog.set_title("Choose certificate").add_filter("Certificate", &["pem", "crt", "cer", "der"]),
                }.add_filter("All files", &["*"]);
                if let Some(path) = dialog.pick_file() {
                    let _ = tx.send(FileAction::ProfilePath(generation, field, path));
                    ctx.request_repaint();
                }
            });
        }
        if let Some(action) = action {
            let result = self.connection_action(action);
            if result.is_ok() && keyboard_selection.is_some()
                && self.connection_manager.draft.as_ref().map(|draft| draft.id) == keyboard_selection {
                self.connection_manager.scroll_to_profile = keyboard_selection;
            }
            if let Err(error) = result {
                self.connection_manager.error = Some(error);
            }
        }
        self.connection_delete_confirmation(ctx);
        if let Some(error) = self.connection_manager.error.as_ref().or(self.error.as_ref())
            && super::error_toast(ctx, error, |_| {}) {
            if self.connection_manager.error.is_some() { self.connection_manager.error = None; }
            else { self.error = None; }
        }
    }

    fn connection_delete_confirmation(&mut self, ctx: &egui::Context) {
        let Some(id) = self.connection_manager.pending_delete else { return; };
        let Some(profile) = self.prefs.saved_connections.profile(id) else {
            self.connection_manager.pending_delete = None;
            return;
        };
        let mut answer = None;
        let frame = egui::Frame::popup(&ctx.style()).inner_margin(16).corner_radius(16);
        let modal = egui::Modal::new(egui::Id::new("delete-saved-connection"))
            .frame(frame).show(ctx, |ui| {
                ui.push_id("delete-connection-content", |ui| {
                    ui.set_width(320.0);
                    ui.label(RichText::new("Delete saved connection?").strong());
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(&profile.name).truncate()).on_hover_text(&profile.name);
                    ui.label("This removes the saved connection and its saved passwords. Your database and its data are unaffected.");
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        let size = egui::vec2(118.0, crate::controls::BUTTON_HEIGHT);
                        if ui.add_sized(size, crate::controls::primary_button(ui, "Cancel").corner_radius(14)).clicked() {
                            answer = Some(false);
                        }
                        if ui.add_sized(size, egui::Button::new("Delete").corner_radius(14)).clicked() {
                            answer = Some(true);
                        }
                    });
                });
            });
        if modal.should_close() { answer = Some(false); }
        if let Some(delete) = answer { self.resolve_connection_delete(delete); }
    }

    fn resolve_connection_delete(&mut self, delete: bool) {
        let Some(id) = self.connection_manager.pending_delete.take() else { return; };
        if delete && let Err(error) = self.connection_action(Action::Delete(id)) {
            self.connection_manager.error = Some(error);
        }
    }

    fn connection_search_navigation(&self, ctx: &egui::Context) -> Option<ProfileId> {
        if self.connection_manager.pending_delete.is_some()
            || !ctx.memory(|m| m.has_focus(egui::Id::new("connection-search")))
            || egui::Popup::is_any_open(ctx) { return None; }
        let forward = ctx.input_mut(|input| {
            if !input.modifiers.is_none() { return None; }
            if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) { Some(true) }
            else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) { Some(false) }
            else { None }
        })?;
        let manager = &self.connection_manager;
        let store = &self.prefs.saved_connections;
        let filtering = !manager.search.trim().is_empty();
        let matches: std::collections::HashSet<_> = store.matching_profiles(&manager.search).into_iter().collect();
        let ordered: Vec<_> = std::iter::once(None)
            .chain(store.groups.iter().map(|group| Some(group.id)))
            .filter(|group| filtering || !manager.collapsed_groups.contains(group))
            .flat_map(|group| store.in_group(group))
            .filter(|profile| matches.contains(&profile.id))
            .map(|profile| profile.id).collect();
        let current = manager.draft.as_ref().and_then(|draft| ordered.iter().position(|id| *id == draft.id));
        let index = match current {
            Some(index) if forward => index.saturating_add(1).min(ordered.len().saturating_sub(1)),
            Some(index) => index.saturating_sub(1),
            None if forward => 0,
            None => ordered.len().saturating_sub(1),
        };
        ordered.get(index).copied()
    }

    fn connection_action(&mut self, action: Action) -> Result<(), String> {
        self.connection_manager.error = None;
        match action {
            Action::Select(id) => {
                if self
                    .connection_manager
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.id == id)
                {
                    self.connection_manager.selection = Some(ListSelection::Profile(id));
                    return Ok(());
                }
                if self.connection_manager.dirty(&self.prefs.saved_connections) {
                    return Err("Save or discard the connection form before switching.".into());
                }
                let profile = self
                    .prefs
                    .saved_connections
                    .profile(id)
                    .ok_or("Connection no longer exists.")?
                    .clone();
                self.connection_manager.select(profile);
            }
            Action::SelectAndOpen(id) => {
                self.connection_action(Action::Select(id))?;
                if self.pending.is_none() {
                    return self.connection_action(Action::OpenWindow);
                }
            }
            Action::NewRedis => {
                if self.connection_manager.dirty(&self.prefs.saved_connections) { return Err("Save or discard the connection form before adding another.".into()); }
                self.connection_manager.select(Profile::draft(String::new(), ConnectionKind::Redis(Default::default())));
            }
            Action::NewMysql(maria) => {
                if self.connection_manager.dirty(&self.prefs.saved_connections) { return Err("Save or discard the connection form before adding another.".into()); }
                let config = crate::connection_profiles::MysqlProfile::default();
                self.connection_manager.select(Profile::draft(String::new(), if maria { ConnectionKind::MariaDb(config) } else { ConnectionKind::Mysql(config) }));
            }
            Action::New(postgres) => {
                if self.connection_manager.dirty(&self.prefs.saved_connections) {
                    return Err("Save or discard the connection form before adding another.".into());
                }
                self.connection_manager.select(Profile::draft(
                    String::new(),
                    if postgres {
                        ConnectionKind::Postgres(PostgresProfile::default())
                    } else {
                        ConnectionKind::SQLite {
                            path: PathBuf::new(),
                        }
                    },
                ));
            }
            Action::OpenWindow => {
                #[cfg(target_arch = "wasm32")]
                if self.connection_manager.draft.as_ref().is_some_and(|draft| matches!(draft.connection, ConnectionKind::Redis(_))) {
                    return Err("Redis server connections require the desktop app. Use Back to database to return to the demo.".into());
                }
                self.connection_action(Action::Save(false))?;
                let profile = self
                    .connection_manager
                    .draft
                    .as_ref()
                    .ok_or("Choose a connection first.")?;
                let connection = match &profile.connection {
                    ConnectionKind::Redis(settings) => crate::session_windows::WindowConnection::Redis { settings: settings.clone(), password: self.connection_manager.password.clone(), sentinel_password: self.connection_manager.sentinel_password.clone() },
                    ConnectionKind::SQLite { path } => {
                        crate::session_windows::WindowConnection::Sqlite(path.clone())
                    }
                    ConnectionKind::Mysql(config) | ConnectionKind::MariaDb(config) => {
                        crate::session_windows::WindowConnection::Mysql(Box::new(config.with_password(self.connection_manager.password.clone())))
                    }
                    ConnectionKind::Postgres(config) => {
                        crate::session_windows::WindowConnection::Postgres(Box::new(
                            config.with_password(self.connection_manager.password.clone()),
                        ))
                    }
                };
                self.window_requests
                    .push(crate::session_windows::WindowRequest {
                        title: profile.name.clone(),
                        recover_sql: false,
                        identity: Some(ProfileIdentity::from(profile)),
                        connection,
                    });
            }
            Action::Save(open) => {
                if open {
                    return self.connection_action(Action::OpenWindow);
                }
                if self.connection_manager.loading_password() {
                    return Err(
                        "Wait for the saved password, or enter a password for this session.".into(),
                    );
                }
                let mut profile = self
                    .connection_manager
                    .draft
                    .clone()
                    .ok_or("Choose a connection first.")?;
                // This persisted flag tracks secure-store lookup, not a user preference.
                let had_sentinel = self.prefs.saved_connections.profile(profile.id).is_some_and(|saved| remembers(saved, CredentialPurpose::RedisSentinel));
                profile.remember_password = !matches!(profile.connection, ConnectionKind::SQLite { .. });
                set_remember(&mut profile, CredentialPurpose::RedisSentinel, true);
                if profile.id.0 == 0 {
                    profile.id = self.prefs.saved_connections.add_profile(profile.clone())?;
                } else {
                    self.prefs
                        .saved_connections
                        .update_profile(profile.clone())?;
                }
                self.connection_manager.selection = Some(ListSelection::Profile(profile.id));
                self.connection_manager.draft =
                    self.prefs.saved_connections.profile(profile.id).cloned();
                self.profiles_changed();
                self.connection_manager.error = None;
                self.connection_manager.saved_password_revision = Some(self.connection_manager.password_revision);
                self.connection_manager.sentinel_saved_password_revision = Some(self.connection_manager.sentinel_password_revision);
                self.connection_manager.sentinel_saved_feedback_revision = Some(self.connection_manager.sentinel_password_revision);
                self.connection_manager.saved_feedback = self.connection_manager.draft.clone().map(|saved| (saved, self.connection_manager.password_revision));
                if matches!(profile.connection, ConnectionKind::Postgres(_) | ConnectionKind::Mysql(_) | ConnectionKind::MariaDb(_) | ConnectionKind::Redis(_)) {
                    if self.connection_manager.credential_delete_retry.contains(&(profile.id, CredentialPurpose::Database)) {
                        self.connection_manager.queue_credential(profile.id, CredentialOperation::Delete);
                    }
                    self.connection_manager.queue_credential(
                        profile.id,
                        CredentialOperation::Write(self.connection_manager.password.clone()),
                    );
                }
                if remembers(&profile, CredentialPurpose::RedisSentinel) {
                    if self.connection_manager.credential_delete_retry.contains(&(profile.id, CredentialPurpose::RedisSentinel)) {
                        self.connection_manager.queue_credential_for(profile.id, CredentialPurpose::RedisSentinel, CredentialOperation::Delete);
                    }
                    self.connection_manager.queue_credential_for(profile.id, CredentialPurpose::RedisSentinel, CredentialOperation::Write(self.connection_manager.sentinel_password.clone()));
                } else if had_sentinel {
                    self.connection_manager.queue_credential_for(profile.id, CredentialPurpose::RedisSentinel, CredentialOperation::Delete);
                }
            }
            Action::Discard => {
                let saved = self
                    .connection_manager
                    .draft
                    .as_ref()
                    .and_then(|draft| self.prefs.saved_connections.profile(draft.id))
                    .cloned();
                if let Some(saved) = saved {
                    self.connection_manager.select(saved);
                } else {
                    self.connection_manager.draft = None;
                    self.connection_manager.password.clear();
                    self.connection_manager.sentinel_password.clear();
                    self.connection_manager.generation =
                        self.connection_manager.generation.wrapping_add(1);
                }
            }
            Action::Duplicate(id) => {
                if self.connection_manager.dirty(&self.prefs.saved_connections) {
                    return Err("Save or discard the connection form before duplicating.".into());
                }
                let new_id = self.prefs.saved_connections.duplicate_profile(id)?;
                let copy = self
                    .prefs
                    .saved_connections
                    .profile(new_id)
                    .expect("created duplicate")
                    .clone();
                self.connection_manager.select(copy);
                self.profiles_changed();
            }
            Action::RequestDelete(id) => {
                self.prefs.saved_connections.profile(id).ok_or("Connection no longer exists.")?;
                self.connection_manager.pending_delete = Some(id);
            }
            Action::Delete(id) => {
                let removed = self.prefs.saved_connections.remove_profile(id)?;
                if removed.remember_password
                    || self.connection_manager.credential_latest.contains_key(&(id, CredentialPurpose::Database))
                {
                    self.connection_manager
                        .queue_credential(id, CredentialOperation::Delete);
                }
                if remembers(&removed, CredentialPurpose::RedisSentinel) || self.connection_manager.credential_latest.contains_key(&(id, CredentialPurpose::RedisSentinel)) {
                    self.connection_manager.queue_credential_for(id, CredentialPurpose::RedisSentinel, CredentialOperation::Delete);
                }
                self.profiles_changed();
                if self.connection_manager.selection == Some(ListSelection::Profile(id)) {
                    self.connection_manager.selection = None;
                }
                if self
                    .connection_manager
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.id == id)
                {
                    self.connection_manager.draft = None;
                    self.connection_manager.password.clear();
                    self.connection_manager.sentinel_password.clear();
                }
            }
            Action::AddGroup => {
                let mut name = "New group".to_owned();
                let mut suffix = 2;
                while self.prefs.saved_connections.groups.iter().any(|group| group.name == name) {
                    name = format!("New group {suffix}"); suffix += 1;
                }
                let id = self.prefs.saved_connections.add_group(name.clone())?;
                self.connection_manager.search.clear();
                self.connection_manager.selection = Some(ListSelection::Group(Some(id)));
                self.connection_manager.rename_group = Some((id, name));
                self.connection_manager.focus_group_name = true;
            }
            Action::RenameGroup(id, name) => {
                self.prefs.saved_connections.rename_group(id, name)?;
                self.connection_manager.rename_group = None;
            }
            Action::DeleteGroup(id) => {
                self.prefs.saved_connections.remove_group(id)?;
                if self.connection_manager.selection == Some(ListSelection::Group(Some(id))) {
                    self.connection_manager.selection = None;
                }
                if let Some(draft) = &mut self.connection_manager.draft
                    && draft.group == Some(id)
                {
                    draft.group = None;
                }
            }
            Action::Move(id, group, index) => {
                if !self.connection_manager.search.trim().is_empty() {
                    return Err("Clear search before reordering connections.".into());
                }
                self.prefs
                    .saved_connections
                    .move_profile(id, group, index)?;
                if let Some(draft) = &mut self.connection_manager.draft
                    && draft.id == id
                {
                    draft.group = group;
                }
            }
            Action::MoveGroup(id, index) => {
                if !self.connection_manager.search.trim().is_empty() {
                    return Err("Clear search before reordering groups.".into());
                }
                self.prefs.saved_connections.move_group(id, index)?;
            }
        }
        Ok(())
    }
}

/// Shift+F10 anchors to the focused row rather than the last pointer position.
fn connection_menu(response: &egui::Response, keyboard_eligible: bool) -> egui::Popup<'_> {
    let ctx = &response.ctx;
    let key = response.id.with("keyboard-context-menu");
    let requested = keyboard_eligible && !egui::Popup::is_any_open(ctx)
        && ctx.input_mut(|input| input.consume_key(egui::Modifiers::SHIFT, egui::Key::F10));
    if requested || response.secondary_clicked() {
        ctx.data_mut(|data| data.insert_temp(key, requested));
    }
    let mut popup = egui::Popup::context_menu(response);
    if ctx.data(|data| data.get_temp::<bool>(key).unwrap_or(false)) {
        popup = popup.anchor(response);
    }
    if requested {
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("connection-menu-needs-focus"), true));
        popup = popup.open_memory(egui::SetOpenCommand::Bool(true));
    }
    popup
}

fn connection_menu_action(ui: &mut egui::Ui, enabled: bool, label: &str) -> egui::Response {
    let response = ui.add_enabled(enabled, egui::Button::new(label));
    if response.enabled() && ui.ctx().data_mut(|data| data.remove_temp::<bool>(egui::Id::new("connection-menu-needs-focus")).unwrap_or(false)) {
        response.request_focus();
    }
    response
}

fn connection_destination_action(ui: &mut egui::Ui, enabled: bool, label: &str) -> egui::Response {
    let response = ui.add_enabled(enabled, egui::Button::new(label));
    // A submenu's first sizing pass is disabled. Keep this request separate from
    // its parent's focus request so later parent actions cannot consume it.
    if response.enabled() && ui.ctx().data_mut(|data| data.remove_temp::<bool>(egui::Id::new("connection-destination-needs-focus")).unwrap_or(false)) {
        response.request_focus();
    }
    response
}

/// One hit target per connection: the badge, title and endpoint select the same row.
fn network_endpoint(host: &str, database: &str, ssh: Option<&SshOptions>) -> String {
    let endpoint = match ssh {
        Some(ssh) => format!("SSH: {}", ssh.host),
        None => host.to_owned(),
    };
    if database.is_empty() { endpoint } else { format!("{endpoint} · {database}") }
}

fn connection_title_color(ui: &egui::Ui, selected: bool) -> Color32 {
    if selected {
        ui.visuals().selection.stroke.color
    } else if ui.visuals().dark_mode {
        Color32::from_gray(238)
    } else {
        ui.visuals().text_color()
    }
}

fn connection_row(ui: &mut egui::Ui, profile: &Profile, selected: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 55.0), egui::Sense::click());
    if selected || response.hovered() {
        ui.painter().rect_filled(
            rect,
            8.0,
            if selected {
                ui.visuals().selection.bg_fill
            } else {
                ui.visuals().widgets.hovered.weak_bg_fill
            },
        );
    }
    let (_badge, color, endpoint) = match &profile.connection {
        ConnectionKind::Redis(config) => ("Re", Color32::from_rgb(210, 60, 50), format!("{}:{}/{}", config.host, config.port, config.database)),
        ConnectionKind::SQLite { path } => (
            "Sl",
            Color32::from_rgb(137, 72, 224),
            path.display().to_string(),
        ),
        ConnectionKind::Mysql(config) => ("My", Color32::from_rgb(216, 140, 48), network_endpoint(&config.host, &config.database, config.ssh.as_ref())),
        ConnectionKind::MariaDb(config) => ("Ma", Color32::from_rgb(45, 156, 167), network_endpoint(&config.host, &config.database, config.ssh.as_ref())),
        ConnectionKind::Postgres(config) => (
            "Pg",
            Color32::from_rgb(0, 141, 204),
            network_endpoint(&config.host, &config.database, config.ssh.as_ref()),
        ),
    };
    let center = egui::pos2(rect.left() + 23.0, rect.center().y);
    crate::icons::paint(ui.painter(), center, "database", 24.0, color);
    let left = rect.left() + 47.0;
    let width = (rect.right() - left - 8.0).max(1.0);
    let foreground = connection_title_color(ui, selected);
    let title = ui.painter().layout_no_wrap(
        profile.name.clone(),
        egui::FontId::new(14.0, egui::TextStyle::Button.resolve(ui.style()).family),
        foreground,
    );
    let painter = ui.painter().with_clip_rect(egui::Rect::from_min_max(
        egui::pos2(left, rect.top()),
        rect.max,
    ));
    painter.galley(
        egui::pos2(left, rect.top() + 7.0),
        title.clone(),
        foreground,
    );
    let tag_x = left + title.size().x + 8.0;
    let tag = ui.painter().layout_no_wrap(
        profile.environment.to_lowercase(),
        egui::FontId::proportional(10.0),
        foreground,
    );
    if tag_x + tag.size().x + 10.0 < rect.right() {
        let tag_rect = egui::Rect::from_min_size(
            egui::pos2(tag_x, rect.top() + 8.0),
            tag.size() + egui::vec2(8.0, 4.0),
        );
        let tint = Color32::from_rgb(profile.color[0], profile.color[1], profile.color[2]);
        painter.rect_filled(tag_rect, 4.0, tint.gamma_multiply(0.3));
        painter.galley(tag_rect.min + egui::vec2(4.0, 2.0), tag, foreground);
    }
    let mut job = egui::text::LayoutJob::simple(
        endpoint.clone(),
        egui::FontId::proportional(12.0),
        if selected {
            foreground.gamma_multiply(0.8)
        } else if ui.visuals().dark_mode {
            Color32::from_gray(166)
        } else {
            ui.visuals().weak_text_color()
        },
        width,
    );
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    painter.galley(egui::pos2(left, rect.top() + 30.0), galley, foreground);
    response.on_hover_text(endpoint)
}

fn connection_search(ui: &mut egui::Ui, text: &mut String) {
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(12.0)
        .inner_margin(egui::Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let editor_width = (ui.available_width() - 14.0 - 18.0 - 8.0).max(0.0);
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(14.0, 20.0), egui::Sense::hover());
                crate::icons::paint(ui.painter(), rect.center(), "search", 14.0, ui.visuals().weak_text_color());
                let search_response = ui.add_sized(
                    [editor_width, 20.0],
                    TextEdit::singleline(text)
                        .id(egui::Id::new("connection-search"))
                        .vertical_align(egui::Align::Center)
                        .frame(false)
                        .margin(egui::Margin::ZERO)
                        .hint_text("Search connections…")
                        .desired_width(editor_width),
                );
                if search_response.has_focus() {
                    ui.ctx().memory_mut(|memory| memory.set_focus_lock_filter(search_response.id,
                        egui::EventFilter { vertical_arrows: true, horizontal_arrows: true, ..Default::default() }));
                }
                // Reserve this slot even while empty. Neither text-edit margins nor
                // button padding may grow a column/window during repeated layout.
                let (clear_rect, response) = ui.allocate_exact_size(
                    egui::vec2(18.0, 20.0),
                    if text.is_empty() {
                        egui::Sense::hover()
                    } else {
                        egui::Sense::click()
                    },
                );
                if !text.is_empty() {
                    crate::icons::paint(ui.painter(), clear_rect.center(), "x", 12.0, ui.visuals().weak_text_color());
                    if response.on_hover_text("Clear search").clicked() {
                        text.clear();
                    }
                }
            });
        });
}


fn ssh_form(ui: &mut egui::Ui, options: &mut Option<SshOptions>, generation: u64, pick: &mut Option<ProfileFile>) -> bool {
    let mut ports_valid = true;
    let mut ssh = options.is_some();
    form_row(ui, "SSH tunnel", |ui| { if form_checkbox(ui, &mut ssh, "Enabled").changed() { *options = ssh.then(SshOptions::default); } });
    if let Some(ssh) = options {
        form_section(ui, "SSH gateway");
        form_text(ui, "Host", &mut ssh.host, false, Some(ProbeField::SshHost));
        let mut use_config = !ssh.ignore_config;
        form_row(ui, "Settings", |ui| {
            if form_checkbox(ui, &mut use_config, "Use SSH config").changed() {
                ssh.ignore_config = !use_config;
            }
        });
        let port_id = egui::Id::new(("ssh-optional-port", generation));
        let mut port = ui.data(|data| data.get_temp::<String>(port_id))
            .unwrap_or_else(|| if ssh.port == 0 { String::new() } else { ssh.port.to_string() });
        status_row(ui, "Port", Some(ProbeField::SshPort), |ui| {
            ui.add_sized([120.0, 28.0], TextEdit::singleline(&mut port)
                .vertical_align(egui::Align::Center)
                .hint_text(if use_config { "From config" } else { "22" }));
        });
        if port.trim().is_empty() { ssh.port = 0; }
        else if let Ok(value) = port.parse::<u16>() && value != 0 { ssh.port = value; }
        else { ports_valid = false; }
        ui.data_mut(|data| data.insert_temp(port_id, port));
        form_text(ui, "User", &mut ssh.user, false, Some(ProbeField::SshUser));
            status_row(ui, "Key", Some(ProbeField::SshIdentity), |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Choose key…").clicked() { *pick = Some(ProfileFile::SshKey); }
                    if let Some(path) = &ssh.identity_file {
                        ui.add(egui::Label::new(path.file_name().unwrap_or_default().to_string_lossy()).truncate()).on_hover_text(path.display().to_string());
                        if ui.small_button("Clear").clicked() { ssh.identity_file = None; }
                    } else { ui.weak(if use_config { "SSH agent / configured keys" } else { "SSH agent / default keys" }); }
                });
            });
        form_row(ui, "", |ui| {
            ui.add(egui::Label::new(RichText::new(if use_config {
                "Blank fields use SSH config defaults. Values entered here override them."
            } else { "Blank fields use the default port, local username and SSH agent." }).weak().small()).wrap());
        });
    }
    ports_valid
}

#[cfg(all(feature = "qa", not(target_arch = "wasm32")))]
impl Rustable {
    pub(crate) fn run_sentinel_preview() -> eframe::Result {
        struct Preview { app: Rustable, frames: u32, requested: bool }
        impl eframe::App for Preview {
            fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
                self.app.connections_window(ctx);
                self.frames += 1;
                for event in ctx.input(|i| i.events.clone()) {
                    if let egui::Event::Screenshot { image, .. } = event {
                        let path = std::env::var_os("RUSTABLE_SENTINEL_CAPTURE").unwrap();
                        std::thread::spawn(move || {
                            let mut bytes = format!("P6\n{} {}\n255\n", image.width(), image.height()).into_bytes();
                            for pixel in &image.pixels { bytes.extend_from_slice(&pixel.to_array()[..3]); }
                            std::fs::write(path, bytes).unwrap();
                        });
                    }
                }
                if self.frames == 12 && !self.requested {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
                    self.requested = true;
                }
                if self.frames < 20 { ctx.request_repaint_after(std::time::Duration::from_millis(50)); }
            }
        }
        eframe::run_native("Rustable Sentinel Preview", eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size(if std::env::var_os("RUSTABLE_SENTINEL_COMPACT").is_some() { [1000.0, 760.0] } else { [1200.0, 1080.0] }), ..Default::default()
        }, Box::new(|cc| {
            crate::fonts::install(&cc.egui_ctx);
            let mut app = Rustable::with_launcher_preferences(&cc.egui_ctx, Preferences::default());
            crate::app::apply_preview_theme(&cc.egui_ctx);
            app.connection_action(Action::NewRedis).unwrap();
            app.connections = true;
            app.child_window = false;
            let draft = app.connection_manager.draft.as_mut().unwrap();
            draft.name = "Production cache".into();
            if let ConnectionKind::Redis(settings) = &mut draft.connection {
                if std::env::var_os("RUSTABLE_REDIS_SECURITY_CAPTURE").is_some() {
                    settings.host = "cache.internal.example.test".into();
                    settings.client_certificate = Some("/certificates/redis-client.pem".into());
                    settings.client_key = Some("/certificates/redis-client-key.pem".into());
                    settings.ssh = Some(SshOptions {
                        host: "gateway.example.test".into(), user: "database".into(), ..Default::default()
                    });
                } else if std::env::var_os("RUSTABLE_CLUSTER_SEEDS_CAPTURE").is_some() {
                    settings.cluster = true;
                    settings.host = "cache-1.example.test".into();
                    settings.cluster_seeds = vec![crate::redis_settings::SentinelSeed { host: "cache-2.example.test".into(), port: 6379 }];
                } else {
                settings.sentinel = Some(crate::redis_settings::Sentinel { service: "primary-cache".into(), seeds: vec![crate::redis_settings::SentinelSeed { host: "sentinel-1.example.test".into(), port: 26379 }], ..Default::default() });
                }
            }
            if std::env::var_os("RUSTABLE_DELETE_CONNECTION_PREVIEW").is_some() {
                app.connection_action(Action::Save(false)).unwrap();
                let id = app.connection_manager.draft.as_ref().unwrap().id;
                app.connection_action(Action::RequestDelete(id)).unwrap();
            }
            Ok(Box::new(Preview { app, frames: 0, requested: false }))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    #[test]
    fn successful_save_reports_exact_saved_draft_and_revision() {
        let ctx = egui::Context::default();
        let mut app = Rustable::with_launcher_preferences(&ctx, Preferences::default());
        app.connection_manager.select(Profile::draft("Saved feedback".into(), ConnectionKind::SQLite { path: PathBuf::from("/tmp/feedback.sqlite") }));
        app.connection_action(Action::Save(false)).unwrap();
        assert!(!app.connection_manager.dirty(&app.prefs.saved_connections));
        let (saved, revision) = app.connection_manager.saved_feedback.as_ref().unwrap();
        assert_eq!(Some(saved), app.connection_manager.draft.as_ref());
        assert_eq!(*revision, app.connection_manager.password_revision);
        assert!(app.prefs.saved_connections.profile(saved.id).is_some());
        app.connection_manager.password_revision += 1;
        assert!(app.connection_manager.dirty(&app.prefs.saved_connections));
        app.connection_action(Action::Save(false)).unwrap();
        assert!(!app.connection_manager.dirty(&app.prefs.saved_connections));
        app.connection_manager.draft.as_mut().unwrap().name = "Unsaved change".into();
        assert!(app.connection_manager.dirty(&app.prefs.saved_connections));
        assert_ne!(app.connection_manager.saved_feedback.as_ref().map(|(saved, _)| saved), app.connection_manager.draft.as_ref());
    }

    #[test]
    fn redis_tls_picker_keeps_encryption_when_verification_is_disabled() {
        use crate::redis_settings::TlsMode;
        let ctx = egui::Context::default();
        let mut app = app();
        app.connections = true;
        app.connection_action(Action::NewRedis).unwrap();
        for _ in 0..3 { manager_frame(&ctx, &mut app, vec![]); }
        let output = manager_frame(&ctx, &mut app, vec![]);
        manager_click(&ctx, &mut app, painted_text(&output, "Verify full").unwrap(), egui::PointerButton::Primary);
        let output = manager_frame(&ctx, &mut app, vec![]);
        manager_click(&ctx, &mut app, painted_text(&output, TlsMode::Require.label()).unwrap(), egui::PointerButton::Primary);
        let output = manager_frame(&ctx, &mut app, vec![]);
        assert!(painted_text(&output, "Encrypted; server identity is not verified.").is_some());
        let ConnectionKind::Redis(profile) = &app.connection_manager.draft.as_ref().unwrap().connection else { panic!() };
        assert!(profile.tls);
        assert!(!profile.verify_tls);
        for (tls, verify) in [(true, true), (true, false), (false, true)] {
            let ConnectionKind::Redis(profile) = &mut app.connection_manager.draft.as_mut().unwrap().connection else { panic!() };
            profile.tls = tls;
            profile.verify_tls = verify;
            app.connection_manager.probe_message = None;
            app.connection_manager.apply_probe_event(ProbeEvent::Finished);
            assert_eq!(app.connection_manager.probe_message.as_deref(), Some(format!("Connection test succeeded · TLS mode: {}", TlsMode::from_flags(tls, verify).label()).as_str()));
        }
    }

    #[test]
    fn sentinel_tls_picker_and_summary_keep_policies_independent() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.connections = true;
        app.connection_action(Action::NewRedis).unwrap();
        let ConnectionKind::Redis(profile) = &mut app.connection_manager.draft.as_mut().unwrap().connection else { panic!() };
        profile.sentinel = Some(Default::default());
        for _ in 0..3 { manager_frame(&ctx, &mut app, vec![]); }
        let output = manager_frame(&ctx, &mut app, vec![]);
        manager_click(&ctx, &mut app, painted_text(&output, "Verify full").unwrap(), egui::PointerButton::Primary);
        let output = manager_frame(&ctx, &mut app, vec![]);
        manager_click(&ctx, &mut app, painted_text(&output, "Require TLS (unverified)").unwrap(), egui::PointerButton::Primary);
        let ConnectionKind::Redis(profile) = &app.connection_manager.draft.as_ref().unwrap().connection else { panic!() };
        assert!(profile.verify_tls);
        assert!(profile.sentinel.as_ref().unwrap().tls);
        assert!(!profile.sentinel.as_ref().unwrap().verify_tls);
        app.connection_manager.apply_probe_event(ProbeEvent::Finished);
        assert_eq!(app.connection_manager.probe_message.as_deref(), Some("Connection test succeeded · Primary TLS: Verify full · Sentinel TLS: Require TLS (unverified)"));
    }

    #[test]
    fn postgres_tls_picker_changes_policy_and_probe_summary_does_not_claim_verification() {
        use crate::connection::PostgresTlsMode;
        let ctx = egui::Context::default();
        let mut app = app();
        app.connections = true;
        app.connection_manager.draft = Some(Profile::draft("PostgreSQL".into(), ConnectionKind::Postgres(PostgresProfile::default())));
        for _ in 0..3 { manager_frame(&ctx, &mut app, vec![]); }
        let output = manager_frame(&ctx, &mut app, vec![]);
        let position = painted_text(&output, "Verify full").unwrap();
        manager_click(&ctx, &mut app, position, egui::PointerButton::Primary);
        let output = manager_frame(&ctx, &mut app, vec![]);
        for mode in PostgresTlsMode::ALL { assert!(painted_text(&output, &format!("{}\n{}", mode.label(), mode.description())).is_some()); }
        let position = painted_text(&output, &format!("Require\n{}", PostgresTlsMode::Require.description())).unwrap();
        manager_click(&ctx, &mut app, position, egui::PointerButton::Primary);
        let output = manager_frame(&ctx, &mut app, vec![]);
        assert!(painted_text(&output, PostgresTlsMode::Require.description()).is_some());
        let ConnectionKind::Postgres(profile) = &app.connection_manager.draft.as_ref().unwrap().connection else { panic!() };
        assert_eq!(profile.tls, PostgresTlsMode::Require);
        for mode in PostgresTlsMode::ALL {
            let ConnectionKind::Postgres(profile) = &mut app.connection_manager.draft.as_mut().unwrap().connection else { panic!() };
            profile.tls = mode;
            app.connection_manager.probe_message = None;
            app.connection_manager.apply_probe_event(ProbeEvent::Finished);
            assert_eq!(app.connection_manager.probe_message.as_deref(), Some(format!("Connection test succeeded · TLS mode: {}", mode.label()).as_str()));
        }
    }

    #[test]
    fn connection_test_summary_distinguishes_tls_and_preserves_failures() {
        for tls in [false, true] {
            for kind in [
                ConnectionKind::Mysql(crate::connection_profiles::MysqlProfile { tls, ..Default::default() }),
                ConnectionKind::MariaDb(crate::connection_profiles::MysqlProfile { tls, ..Default::default() }),

            ] {
                let mut manager = Manager { draft: Some(Profile::draft("Test".into(), kind)), ..Default::default() };
                manager.apply_probe_event(ProbeEvent::Success(vec![ProbeField::Host]));
                manager.apply_probe_event(ProbeEvent::Finished);
                assert_eq!(manager.probe_message.as_deref(), Some(if tls { "Connection test succeeded · TLS verified" } else { "Connection test succeeded · Database TLS disabled" }));
                manager.probe_message = None;
                manager.apply_probe_event(ProbeEvent::Failed(vec![ProbeField::Tls], "Certificate rejected".into()));
                manager.apply_probe_event(ProbeEvent::Finished);
                assert_eq!(manager.probe_message.as_deref(), Some("Certificate rejected"));
            }
        }
    }

    #[test]
    fn mysql_and_mariadb_profiles_open_windows_without_persisting_passwords() {
        for maria in [false, true] {
            let mut app = app();
            app.connection_action(Action::NewMysql(maria)).unwrap();
            let draft = app.connection_manager.draft.as_mut().unwrap();
            draft.name = if maria { "MariaDB fixture" } else { "MySQL fixture" }.into();
            let config = match &mut draft.connection {
                ConnectionKind::Mysql(config) | ConnectionKind::MariaDb(config) => config,
                _ => panic!("MySQL-compatible profile expected"),
            };
            config.host = "127.0.0.1".into();
            config.database = "rustable_test".into();
            config.port = if maria { 43317 } else { 43316 };
            app.connection_manager.password = "MYSQL_WINDOW_SECRET".into();
            app.connection_action(Action::Save(true)).unwrap();
            let requests = app.take_window_requests();
            assert_eq!(requests.len(), 1);
            assert!(matches!(&requests[0].connection, crate::session_windows::WindowConnection::Mysql(config)
                if config.password == "MYSQL_WINDOW_SECRET" && config.database == "rustable_test"));
            let json = serde_json::to_string(&app.prefs.saved_connections).unwrap();
            assert!(!json.contains("MYSQL_WINDOW_SECRET"));
            let restored: crate::connection_profiles::ConnectionProfiles = serde_json::from_str(&json).unwrap();
            assert_eq!(restored.profiles.len(), 1);
            assert_eq!(restored.profiles[0].connection, app.prefs.saved_connections.profiles[0].connection);
            assert!(app.pending.is_none());
        }
    }
    include!("redis_connection_benchmark.rs");
    include!("click_benchmark.rs");
    include!("postgres_connection_benchmark.rs");
    fn app() -> Rustable {
        let mut app = Rustable::with_preferences(&egui::Context::default(), Preferences::default());
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while app.pending.is_some() && Instant::now() < deadline {
            app.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(app.pending.is_none());
        app
    }
    #[test]
    #[ignore = "manual delete confirmation CPU measurements"]
    fn connection_delete_dialog_frame_benchmark() {
        for width in [500.0, 1100.0] {
            let ctx = egui::Context::default();
            let mut app = app();
            app.connection_action(Action::NewRedis).unwrap();
            app.connection_manager.draft.as_mut().unwrap().name = "Production cache".repeat(20);
            app.connection_action(Action::Save(false)).unwrap();
            let id = app.connection_manager.draft.as_ref().unwrap().id;
            app.connection_action(Action::RequestDelete(id)).unwrap();
            let mut samples = Vec::new();
            for frame in 0..180 {
                let start = std::time::Instant::now();
                let output = ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 760.0))),
                    time: Some(frame as f64 / 120.0 + if frame >= 100 { 30.0 } else { 0.0 }),
                    ..Default::default()
                }, |ctx| app.connection_delete_confirmation(ctx));
                let _ = ctx.tessellate(output.shapes, output.pixels_per_point);
                if frame >= 20 { samples.push(start.elapsed().as_secs_f64() * 1000.0); }
            }
            assert!(app.prefs.saved_connections.profile(id).is_some());
            samples.sort_by(f64::total_cmp);
            crate::ui_benchmark::report(&format!("connection/delete-dialog/{width}"), &samples);
        }
    }

    #[test]
    fn deleting_saved_connection_requires_confirmation_and_cancel_preserves_draft() {
        let mut app = app();
        app.connection_action(Action::NewRedis).unwrap();
        app.connection_manager.draft.as_mut().unwrap().name = "Production cache".into();
        app.connection_action(Action::Save(false)).unwrap();
        let id = app.connection_manager.draft.as_ref().unwrap().id;
        app.connection_manager.draft.as_mut().unwrap().name = "Unsaved name".into();
        app.connection_action(Action::RequestDelete(id)).unwrap();
        assert!(app.prefs.saved_connections.profile(id).is_some());
        assert!(!app.connection_manager.credential_pending.iter().any(|pending| matches!(pending.kind, CredentialKind::Delete)));
        let ctx = egui::Context::default();
        for frame in 0..3 {
            let _ = ctx.run(egui::RawInput {
                events: if frame == 2 { vec![egui::Event::Key {
                    key: egui::Key::Escape, physical_key: None, pressed: true,
                    repeat: false, modifiers: egui::Modifiers::NONE,
                }] } else { vec![] },
                ..Default::default()
            }, |ctx| app.connection_delete_confirmation(ctx));
        }
        assert!(app.connection_manager.pending_delete.is_none());
        assert!(app.prefs.saved_connections.profile(id).is_some());
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().name, "Unsaved name");
        app.resolve_connection_delete(true);
        assert!(app.prefs.saved_connections.profile(id).is_some());
        app.connection_action(Action::RequestDelete(id)).unwrap();
        app.resolve_connection_delete(true);
        assert!(app.prefs.saved_connections.profile(id).is_none());
        assert!(app.connection_manager.draft.is_none());
    }

    #[test]
    fn probe_fill_stays_inside_input_without_changing_layout() {
        for width in [300.0, 700.0] {
            let ctx = egui::Context::default();
            let render = |status: Option<FieldStatus>| {
                ctx.data_mut(|data| data.insert_temp(egui::Id::new("connection-probe-status"),
                    status.map(|status| vec![(ProbeField::Host, status)]).unwrap_or_default()));
                ctx.run(egui::RawInput::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.set_max_width(width);
                        form_text(ui, "Host", &mut "localhost".to_owned(), false, Some(ProbeField::Host));
                    });
                })
            };
            let input_rect = |output: &egui::FullOutput, fill| output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == fill => Some(rect.rect), _ => None,
            }).unwrap();
            for dark in [false, true] {
                ctx.set_visuals(if dark { egui::Visuals::dark() } else { egui::Visuals::light() });
                let plain = render(None);
                let rect = input_rect(&plain, ctx.style().visuals.extreme_bg_color);
                for (status, fill) in [
                    (FieldStatus::Success, if dark { Color32::from_rgb(31, 55, 41) } else { Color32::from_rgb(231, 245, 235) }),
                    (FieldStatus::Failed("Connection refused".into()), if dark { Color32::from_rgb(65, 35, 39) } else { Color32::from_rgb(253, 234, 234) }),
                ] {
                    assert_eq!(input_rect(&render(Some(status)), fill), rect);
                }
            }
        }
    }

    #[test]
    fn port_text_is_compact_left_aligned_and_invalid_input_is_retained() {
        let ctx = egui::Context::default();
        let mut host = "localhost".to_owned();
        let mut port = 5432;
        let mut host_rect = egui::Rect::NOTHING;
        let mut port_rect = egui::Rect::NOTHING;
        let mut port_id = egui::Id::NULL;
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_max_width(400.0);
                ui.spacing_mut().interact_size.y = 28.0;
                host_rect = ui
                    .scope(|ui| form_text(ui, "Host", &mut host, false, Some(ProbeField::Host)))
                    .response
                    .rect;
                port_rect = ui
                    .scope(|ui| {
                        port_id = ui.make_persistent_id((
                            "connection-port-text",
                            format!("{:?}", ProbeField::Port),
                            1_u64,
                        ));
                        assert!(form_port(ui, &mut port, ProbeField::Port, 1));
                    })
                    .response
                    .rect;
            });
        });
        assert!(
            (host_rect.height() - port_rect.height()).abs() < 1.0,
            "host {host_rect:?}, port {port_rect:?}"
        );
        let number = painted_text(&output, "5432").unwrap();
        assert!(
            number.x < port_rect.left() + 195.0,
            "numeric value should sit at the left input edge"
        );
        assert!(port_rect.width() <= 245.0, "port input should be compact");
        ctx.data_mut(|data| {
            data.insert_temp(
                port_id,
                PortEdit {
                    text: "999999".into(),
                    committed: 5432,
                },
            )
        });
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.scope(|ui| {
                    form_text(ui, "Host", &mut host, false, Some(ProbeField::Host));
                });
                ui.scope(|ui| {
                    assert!(!form_port(ui, &mut port, ProbeField::Port, 1));
                });
            });
        });
        assert_eq!(
            port, 5432,
            "invalid transient text must not change the connection port"
        );
        assert_eq!(
            ctx.data(|data| data.get_temp::<PortEdit>(port_id))
                .unwrap()
                .text,
            "999999"
        );
    }

    fn settle_credentials(app: &mut Rustable) {
        let start = std::time::Instant::now();
        while !app.connection_manager.credential_pending.is_empty() {
            app.poll_credentials();
            assert!(start.elapsed() < std::time::Duration::from_secs(3));
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    #[test]
    fn sentinel_keychain_failures_only_disable_the_failed_credential_scope() {
        use crate::credential_store::{Backend, MemoryBackend};
        struct SelectiveFailure { inner: MemoryBackend, fail_sentinel: bool }
        impl Backend for SelectiveFailure {
            fn read(&self, account: &str) -> Result<Option<String>, String> { self.inner.read(account) }
            fn write(&self, account: &str, password: &str) -> Result<(), String> {
                if account.contains("-redis-sentinel-") == self.fail_sentinel { Err("simulated secure-store failure".into()) }
                else { self.inner.write(account, password) }
            }
            fn delete(&self, account: &str) -> Result<(), String> { self.inner.delete(account) }
        }
        for fail_sentinel in [false, true] {
            let mut app = app();
            app.connection_manager.credentials = Some(CredentialWorker::with_backend(std::sync::Arc::new(SelectiveFailure { inner: MemoryBackend::default(), fail_sentinel })));
            app.connection_action(Action::NewRedis).unwrap();
            let profile = app.connection_manager.draft.as_mut().unwrap();
            profile.name = "Scoped failure".into();
            let ConnectionKind::Redis(settings) = &mut profile.connection else { panic!() };
            settings.sentinel = Some(Default::default());
            app.connection_manager.password = "DATA_ONLY_IN_MEMORY_ON_FAILURE".into();
            app.connection_manager.sentinel_password = "SENTINEL_ONLY_IN_MEMORY_ON_FAILURE".into();
            app.connection_action(Action::Save(false)).unwrap();
            settle_credentials(&mut app);
            let profile = app.connection_manager.draft.as_ref().unwrap();
            assert_eq!(remembers(profile, CredentialPurpose::Database), fail_sentinel);
            assert_eq!(remembers(profile, CredentialPurpose::RedisSentinel), !fail_sentinel);
            assert_eq!(app.prefs.saved_connections.profile(profile.id), Some(profile));
            assert_eq!(app.connection_manager.password, "DATA_ONLY_IN_MEMORY_ON_FAILURE");
            assert_eq!(app.connection_manager.sentinel_password, "SENTINEL_ONLY_IN_MEMORY_ON_FAILURE");
            assert!(app.connection_manager.error.as_ref().unwrap().contains("session-only"));
            assert!(app.connection_manager.saved_feedback.is_none());
        }
    }
    #[test]
    fn sentinel_credentials_survive_scoped_edits_and_private_window_handoff() {
        use crate::credential_store::{Backend, MemoryBackend};
        let backend = std::sync::Arc::new(MemoryBackend::default());
        let mut app = app();
        app.connection_manager.credentials = Some(CredentialWorker::with_backend(backend.clone()));
        app.connection_action(Action::NewRedis).unwrap();
        let profile = app.connection_manager.draft.as_mut().unwrap();
        profile.name = "Sentinel profile".into();
        let ConnectionKind::Redis(settings) = &mut profile.connection else { panic!() };
        settings.sentinel = Some(Default::default());
        app.connection_manager.password = "REDIS_DATA_SECRET_A".into();
        app.connection_manager.sentinel_password = "SENTINEL_SECRET_A".into();
        app.connection_action(Action::Save(false)).unwrap();
        settle_credentials(&mut app);
        let profile = app.connection_manager.draft.clone().unwrap();
        let id = profile.id;
        assert!(remembers(&profile, CredentialPurpose::Database));
        assert!(remembers(&profile, CredentialPurpose::RedisSentinel));
        app.connection_manager.select(profile);
        // Only the discovery read becomes stale; the data password still loads.
        app.connection_manager.sentinel_password = "SENTINEL_TYPED_SECRET".into();
        app.connection_manager.sentinel_password_revision += 1;
        settle_credentials(&mut app);
        assert_eq!(app.connection_manager.password, "REDIS_DATA_SECRET_A");
        assert_eq!(app.connection_manager.sentinel_password, "SENTINEL_TYPED_SECRET");
        app.connection_action(Action::OpenWindow).unwrap();
        settle_credentials(&mut app);
        let crate::session_windows::WindowConnection::Redis { password, sentinel_password, .. } = &app.window_requests.last().unwrap().connection else { panic!() };
        assert_eq!(password, "REDIS_DATA_SECRET_A");
        assert_eq!(sentinel_password, "SENTINEL_TYPED_SECRET");
        let mut storage = Storage::default();
        app.save_with_window_documents(&mut storage, vec![]);
        assert!(!storage.0["workspace"].contains("SECRET"));
        let copied = app.prefs.saved_connections.duplicate_profile(id).unwrap();
        let copied = app.prefs.saved_connections.profile(copied).unwrap();
        assert!(!remembers(copied, CredentialPurpose::Database));
        assert!(!remembers(copied, CredentialPurpose::RedisSentinel));
        app.connection_action(Action::Delete(id)).unwrap();
        settle_credentials(&mut app);
        assert!(backend.read(&format!("connection-{}-password", id.0)).unwrap().is_none());
        assert!(backend.read(&format!("connection-{}-redis-sentinel-password", id.0)).unwrap().is_none());
        assert!(app.connection_manager.password.is_empty());
        assert!(app.connection_manager.sentinel_password.is_empty());
    }
    #[test]
    fn saving_automatically_remembers_and_updates_password_without_serializing_it() {
        for action in [Action::New(true), Action::NewMysql(false), Action::NewMysql(true), Action::NewRedis] {
            let mut app = app();
            app.connection_action(action).unwrap();
            app.connection_manager.draft.as_mut().unwrap().name = "Secure profile".into();
            app.connection_manager
                .draft
                .as_mut()
                .unwrap()
                .remember_password = false;
            app.connection_manager.password = "CREDENTIAL_SECRET".into();
            app.connection_action(Action::Save(false)).unwrap();
            settle_credentials(&mut app);
            let profile = app.connection_manager.draft.clone().unwrap();
            let id = profile.id;
            app.connection_manager.select(profile);
            assert!(app.connection_manager.loading_password());
            assert!(app.connection_action(Action::Save(true)).is_err());
            settle_credentials(&mut app);
            assert_eq!(app.connection_manager.password, "CREDENTIAL_SECRET");
            let mut storage = Storage::default();
            app.save_with_window_documents(&mut storage, vec![]);
            assert!(!storage.0["workspace"].contains("CREDENTIAL_SECRET"));
            app.connection_manager
                .draft
                .as_mut()
                .unwrap()
                .remember_password = false;
            app.connection_manager.password = "UPDATED_SECRET".into();
            app.connection_action(Action::Save(false)).unwrap();
            settle_credentials(&mut app);
            let remembered = app.prefs.saved_connections.profile(id).unwrap().clone();
            assert!(remembered.remember_password);
            app.connection_manager.select(remembered);
            settle_credentials(&mut app);
            assert_eq!(app.connection_manager.password, "UPDATED_SECRET");
            app.connection_action(Action::Delete(id)).unwrap();
            settle_credentials(&mut app);
        }
    }
    struct LockedCredentials;
    impl crate::credential_store::Backend for LockedCredentials {
        fn read(&self, _: &str) -> Result<Option<String>, String> {
            Err("locked".into())
        }
        fn write(&self, _: &str, _: &str) -> Result<(), String> {
            Err("locked".into())
        }
        fn delete(&self, _: &str) -> Result<(), String> {
            Err("locked".into())
        }
    }
    #[test]
    fn unavailable_keychain_keeps_password_session_only_and_delete_failure_is_retryable() {
        let mut app = app();
        app.connection_manager.credentials = Some(CredentialWorker::with_backend(
            std::sync::Arc::new(LockedCredentials),
        ));
        app.connection_action(Action::New(true)).unwrap();
        app.connection_manager.draft.as_mut().unwrap().name = "Locked store".into();
        app.connection_manager
            .draft
            .as_mut()
            .unwrap()
            .remember_password = true;
        app.connection_manager.password = "SESSION_ONLY".into();
        app.connection_action(Action::Save(false)).unwrap();
        settle_credentials(&mut app);
        let id = app.connection_manager.draft.as_ref().unwrap().id;
        assert!(
            !app.prefs
                .saved_connections
                .profile(id)
                .unwrap()
                .remember_password
        );
        assert!(
            !app.connection_manager
                .draft
                .as_ref()
                .unwrap()
                .remember_password
        );
        assert_eq!(app.connection_manager.password, "SESSION_ONLY");
        assert!(
            app.connection_manager
                .error
                .as_deref()
                .unwrap()
                .contains("session-only")
        );
        app.connection_manager
            .queue_credential(id, CredentialOperation::Delete);
        settle_credentials(&mut app);
        assert!(app.connection_manager.credential_delete_retry.contains(&(id, CredentialPurpose::Database)));
        app.connection_action(Action::Save(false)).unwrap();
        assert!(
            app.connection_manager
                .credential_pending
                .iter()
                .any(|pending| matches!(pending.kind, CredentialKind::Delete))
        );
        settle_credentials(&mut app);
    }
    struct DelayedCredentials {
        release: std::sync::Mutex<bool>,
        ready: std::sync::Condvar,
    }
    impl crate::credential_store::Backend for DelayedCredentials {
        fn read(&self, _: &str) -> Result<Option<String>, String> {
            let mut release = self.release.lock().unwrap();
            while !*release {
                release = self.ready.wait(release).unwrap();
            }
            Ok(Some("OLD_STORED_SECRET".into()))
        }
        fn write(&self, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn delete(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
    }
    #[test]
    fn delayed_secure_reads_cannot_overwrite_typed_password_or_another_profile() {
        for switch_profile in [false, true] {
            let mut app = app();
            let backend = std::sync::Arc::new(DelayedCredentials {
                release: std::sync::Mutex::new(false),
                ready: std::sync::Condvar::new(),
            });
            app.connection_manager.credentials =
                Some(CredentialWorker::with_backend(backend.clone()));
            let mut profile = Profile::draft(
                "Remembered".into(),
                ConnectionKind::Postgres(PostgresProfile::default()),
            );
            profile.id = ProfileId(123);
            profile.remember_password = true;
            app.connection_manager.select(profile);
            if switch_profile {
                app.connection_manager.select(Profile::draft(
                    "Other".into(),
                    ConnectionKind::Postgres(PostgresProfile::default()),
                ));
            }
            app.connection_manager.password = "TYPED_NOW".into();
            app.connection_manager.password_revision += 1;
            *backend.release.lock().unwrap() = true;
            backend.ready.notify_all();
            settle_credentials(&mut app);
            assert_eq!(app.connection_manager.password, "TYPED_NOW");
        }
    }

    #[test]
    fn probe_progress_is_field_specific_and_edits_invalidate_results() {
        let mut manager = Manager::default();
        manager.select(Profile::draft(
            "Test".into(),
            ConnectionKind::Postgres(PostgresProfile::default()),
        ));
        manager.probe_snapshot = Some((manager.draft.clone().unwrap(), manager.password.clone(), manager.sentinel_password.clone()));
        manager.apply_probe_event(ProbeEvent::Success(vec![
            ProbeField::SshHost,
            ProbeField::SshIdentity,
        ]));
        manager.apply_probe_event(ProbeEvent::Running(vec![
            ProbeField::Host,
            ProbeField::User,
            ProbeField::Password,
        ]));
        manager.apply_probe_event(ProbeEvent::Failed(
            vec![ProbeField::Password, ProbeField::User],
            "Authentication rejected (28P01)".into(),
        ));
        manager.apply_probe_event(ProbeEvent::Finished);
        assert!(
            manager
                .probe_status
                .contains(&(ProbeField::SshIdentity, FieldStatus::Success))
        );
        assert!(
            manager
                .probe_status
                .iter()
                .any(|(field, status)| *field == ProbeField::Password
                    && matches!(status, FieldStatus::Failed(_)))
        );
        assert_eq!(
            manager.probe_message.as_deref(),
            Some("Authentication rejected (28P01)")
        );
        manager.password = "changed".into();
        manager.poll_probe();
        assert!(manager.probe_status.is_empty());
        assert!(manager.probe_snapshot.is_none());
        assert!(manager.probe_message.is_none());
    }

    #[test]
    fn testing_sqlite_does_not_save_connect_or_queue_a_window() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("probe.sqlite");
        rusqlite::Connection::open(&path).unwrap();
        let mut app = app();
        app.connection_manager.select(Profile::draft(
            "Unsaved test".into(),
            ConnectionKind::SQLite { path },
        ));
        app.connection_manager
            .start_probe(&egui::Context::default());
        let start = std::time::Instant::now();
        while app.connection_manager.probe.is_some() {
            app.connection_manager.poll_probe();
            assert!(start.elapsed() < std::time::Duration::from_secs(3));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            app.connection_manager
                .probe_status
                .contains(&(ProbeField::File, FieldStatus::Success))
        );
        assert!(app.pending.is_none());
        assert!(app.take_window_requests().is_empty());
        assert!(app.prefs.saved_connections.profiles.is_empty());
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().id.0, 0);
    }

    fn connect_saved_test_session(app: &mut Rustable) {
        app.connection_action(Action::Save(true)).unwrap();
        let request = app.take_window_requests().pop().unwrap();
        let identity = request.identity.unwrap();
        match request.connection {
            crate::session_windows::WindowConnection::Sqlite(path) => app.dispatch(
                Command::Open(Some(path.clone())),
                Pending::ConnectProfile {
                    recent: Some(path),
                    identity,
                },
            ),
            _ => panic!("SQLite identity fixture expected"),
        }
    }

    fn manager_frame(
        ctx: &egui::Context,
        app: &mut Rustable,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| app.connections_window(ctx),
        )
    }
    fn painted_text(output: &egui::FullOutput, value: &str) -> Option<egui::Pos2> {
        fn find(shape: &egui::Shape, value: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == value => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, value)),
                _ => None,
            }
        }
        output
            .shapes
            .iter()
            .find_map(|shape| find(&shape.shape, value))
    }
    fn manager_click(
        ctx: &egui::Context,
        app: &mut Rustable,
        pos: egui::Pos2,
        button: egui::PointerButton,
    ) {
        for pressed in [true, false] {
            let _ = manager_frame(
                ctx,
                app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    }
    #[test]
    fn double_click_opens_saved_connection_in_filtered_and_normal_list() {
        for filtering in [false, true] {
            let ctx = egui::Context::default();
            let mut app = app();
            app.connection_action(Action::New(false)).unwrap();
            let draft = app.connection_manager.draft.as_mut().unwrap();
            draft.name = "Double click fixture".into();
            draft.connection = ConnectionKind::SQLite { path: PathBuf::from(":memory:") };
            app.connection_action(Action::Save(false)).unwrap();
            let id = app.connection_manager.draft.as_ref().unwrap().id;
            app.connections = true;
            if filtering { app.connection_manager.search = "Double click".into(); }
            manager_frame(&ctx, &mut app, vec![]);
            let output = manager_frame(&ctx, &mut app, vec![]);
            let pos = painted_text(&output, "Double click fixture").unwrap();
            manager_click(&ctx, &mut app, pos, egui::PointerButton::Primary);
            assert!(app.window_requests.is_empty(), "single click only selects");
            manager_click(&ctx, &mut app, pos, egui::PointerButton::Primary);
            assert_eq!(app.window_requests.len(), 1);
            assert_eq!(app.window_requests[0].identity.as_ref().unwrap().id, id);
        }
    }

    #[test]
    fn batched_native_double_click_opens_only_the_clicked_profile_and_preserves_dirty_guard() {
        for filtering in [false, true] {
            for dirty in [false, true] {
                let ctx = egui::Context::default();
                let mut app = app();
                let mut ids = Vec::new();
                for name in ["Native first", "Native second"] {
                    app.connection_action(Action::New(false)).unwrap();
                    let draft = app.connection_manager.draft.as_mut().unwrap();
                    draft.name = name.into();
                    draft.connection = ConnectionKind::SQLite { path: PathBuf::from(":memory:") };
                    app.connection_action(Action::Save(false)).unwrap();
                    ids.push(app.connection_manager.draft.as_ref().unwrap().id);
                }
                app.connections = true;
                if filtering { app.connection_manager.search = "Native".into(); }
                if dirty { app.connection_manager.draft.as_mut().unwrap().name = "Unsaved changes".into(); }
                manager_frame(&ctx, &mut app, vec![]);
                let output = manager_frame(&ctx, &mut app, vec![]);
                let pos = painted_text(&output, "Native first").unwrap();
                let mut events = vec![egui::Event::PointerMoved(pos)];
                for count in [1, 2] {
                    for pressed in [true, false] {
                        events.push(egui::Event::PointerClickCount(count));
                        events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
                    }
                }
                manager_frame(&ctx, &mut app, events);
                if dirty {
                    assert!(app.window_requests.is_empty());
                    assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, ids[1]);
                    assert_eq!(app.connection_manager.draft.as_ref().unwrap().name, "Unsaved changes");
                } else {
                    assert_eq!(app.window_requests.len(), 1);
                    assert_eq!(app.window_requests[0].identity.as_ref().unwrap().id, ids[0]);
                }
            }
        }
    }

    #[test]
    fn first_launch_offers_engines_without_an_empty_connection_list() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.connections = true;
        manager_frame(&ctx, &mut app, vec![]);
        let output = manager_frame(&ctx, &mut app, vec![]);
        assert!(painted_text(&output, "Welcome to Rustable").is_some());
        assert!(painted_text(&output, "Ungrouped").is_none());
        let sqlite = painted_text(&output, "SQLite").unwrap();
        manager_click(&ctx, &mut app, sqlite, egui::PointerButton::Primary);
        assert!(matches!(app.connection_manager.draft.as_ref().unwrap().connection, ConnectionKind::SQLite { .. }));
        let output = manager_frame(&ctx, &mut app, vec![]);
        assert!(painted_text(&output, "Welcome to Rustable").is_none());
    }

    #[test]
    fn new_group_is_created_and_named_inline() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.connections = true;
        manager_frame(&ctx, &mut app, vec![]);
        let output = manager_frame(&ctx, &mut app, vec![]);
        let button = painted_text(&output, "New group").unwrap();
        manager_click(&ctx, &mut app, button, egui::PointerButton::Primary);
        assert_eq!(app.prefs.saved_connections.groups.len(), 1);
        let id = app.prefs.saved_connections.groups[0].id;
        manager_frame(&ctx, &mut app, vec![]);
        assert!(ctx.memory(|memory| memory.has_focus(egui::Id::new(("rename-connection-group", id.0)))));
        manager_frame(&ctx, &mut app, vec![egui::Event::Text("Production".into())]);
        manager_frame(&ctx, &mut app, vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        assert_eq!(app.prefs.saved_connections.groups[0].name, "Production");
        assert!(app.connection_manager.rename_group.is_none());
        app.connection_action(Action::AddGroup).unwrap();
        manager_frame(&ctx, &mut app, vec![]);
        manager_frame(&ctx, &mut app, vec![egui::Event::Text("Discard this name".into())]);
        manager_frame(&ctx, &mut app, vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
        assert_eq!(app.prefs.saved_connections.groups[1].name, "New group");
        assert!(app.connection_manager.rename_group.is_none());
    }
    #[test]
    fn search_enter_connects_only_visible_valid_selection() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.connection_action(Action::New(true)).unwrap();
        app.connection_manager.draft.as_mut().unwrap().name = "Keyboard connect".into();
        app.connection_action(Action::Save(false)).unwrap();
        let id = app.connection_manager.draft.as_ref().unwrap().id;
        app.connections = true;
        manager_frame(&ctx, &mut app, vec![]);
        let enter = |app: &mut Rustable| {
            ctx.memory_mut(|m| m.request_focus(egui::Id::new("connection-search")));
            manager_frame(&ctx, app, vec![egui::Event::Key {
                key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
        };
        app.connection_manager.search = "no matching profile".into();
        enter(&mut app);
        assert!(app.window_requests.is_empty());
        app.connection_manager.search.clear();
        app.connection_manager.collapsed_groups.insert(None);
        enter(&mut app);
        assert!(app.window_requests.is_empty());
        app.connection_manager.collapsed_groups.clear();
        app.connection_manager.draft.as_mut().unwrap().name.clear();
        enter(&mut app);
        assert!(app.window_requests.is_empty(), "invalid forms cannot connect");
        app.connection_manager.draft.as_mut().unwrap().name = "Keyboard connect".into();
        app.connection_manager.search = "Keyboard".into();
        app.connection_manager.credential_pending.push(CredentialPending {
            token: 0, id, purpose: CredentialPurpose::Database, generation: app.connection_manager.generation,
            kind: CredentialKind::Read(app.connection_manager.password_revision),
        });
        enter(&mut app);
        assert!(app.window_requests.is_empty(), "wait for pending saved password");
        app.connection_manager.credential_pending.clear();
        enter(&mut app);
        assert_eq!(app.window_requests.len(), 1);
        assert_eq!(app.window_requests[0].identity.as_ref().unwrap().id, id);
        assert_eq!(app.window_requests[0].title, "Keyboard connect");
    }
    #[test]
    fn restored_connection_keyboard_order_respects_groups_collapse_and_search() {
        let ctx = egui::Context::default();
        let mut app = app();
        let a = app.prefs.saved_connections.add_group("First group".into()).unwrap();
        let b = app.prefs.saved_connections.add_group("Second group".into()).unwrap();
        let mut ids = Vec::new();
        // Storage insertion order deliberately differs from display group order.
        for group in [Some(b), None, Some(a)] {
            let mut profile = Profile::draft("Same name".into(), ConnectionKind::Postgres(PostgresProfile::default()));
            profile.group = group;
            ids.push(app.prefs.saved_connections.add_profile(profile).unwrap());
        }
        app.prefs.saved_connections = serde_json::from_str(
            &serde_json::to_string(&app.prefs.saved_connections).unwrap()).unwrap();
        app.connections = true;
        manager_frame(&ctx, &mut app, vec![]);
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("connection-search")));
        manager_frame(&ctx, &mut app, vec![]);
        let down = || vec![egui::Event::Key { key: egui::Key::ArrowDown, physical_key: None,
            pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }];
        for expected in [ids[1], ids[2], ids[0]] {
            manager_frame(&ctx, &mut app, down());
            assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, expected);
        }
        app.connection_manager.draft = None;
        app.connection_manager.collapsed_groups.insert(Some(a));
        for expected in [ids[1], ids[0]] {
            manager_frame(&ctx, &mut app, down());
            assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, expected);
        }
        // Searching a collapsed group's name reveals and selects its member.
        app.connection_manager.search = "First group".into();
        manager_frame(&ctx, &mut app, down());
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, ids[2]);
        assert!(app.window_requests.is_empty());
    }
    #[test]
    fn long_connection_list_keyboard_selection_scrolls_and_uses_profile_ids() {
        let ctx = egui::Context::default();
        let mut app = app();
        let mut ids = Vec::new();
        for index in 0..60 {
            app.connection_action(Action::New(true)).unwrap();
            app.connection_manager.draft.as_mut().unwrap().name = match index {
                1 | 2 => "Same display name".into(),
                59 => "Last connection".into(),
                _ => format!("Connection {index:02}"),
            };
            app.connection_action(Action::Save(false)).unwrap();
            ids.push(app.connection_manager.draft.as_ref().unwrap().id);
        }
        app.connection_manager.draft = None;
        app.connections = true;
        let visible = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().any(|clipped| {
                if let egui::Shape::Text(text) = &clipped.shape {
                    let center = text.pos + text.galley.size() * 0.5;
                    text.galley.text() == label && center.x < 400.0
                        && clipped.clip_rect.contains(center)
                        && (0.0..900.0).contains(&center.y)
                } else { false }
            })
        };
        let initial = manager_frame(&ctx, &mut app, vec![]);
        assert!(!visible(&initial, "Last connection"));
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("connection-search")));
        manager_frame(&ctx, &mut app, vec![]);
        for id in &ids {
            manager_frame(&ctx, &mut app, vec![egui::Event::Key {
                key: egui::Key::ArrowDown, physical_key: None, pressed: true,
                repeat: false, modifiers: egui::Modifiers::NONE,
            }]);
            assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, *id);
        }
        // Scroll animation is advanced by rendered frames, not wall-clock sleeps.
        let mut output = manager_frame(&ctx, &mut app, vec![]);
        for _ in 0..60 { output = manager_frame(&ctx, &mut app, vec![]); }
        assert!(visible(&output, "Last connection"), "selected list row must be inside its clipped viewport");
        assert!(ctx.memory(|m| m.has_focus(egui::Id::new("connection-search"))));
        assert!(app.window_requests.is_empty());
    }
    #[test]
    fn search_arrows_select_visible_profiles_without_discarding_dirty_forms() {
        let ctx = egui::Context::default();
        let mut app = app();
        let mut ids = Vec::new();
        for name in ["Alpha", "Beta", "Gamma"] {
            app.connection_action(Action::New(true)).unwrap();
            app.connection_manager.draft.as_mut().unwrap().name = name.into();
            app.connection_action(Action::Save(false)).unwrap();
            ids.push(app.connection_manager.draft.as_ref().unwrap().id);
        }
        app.connection_manager.draft = None;
        app.connections = true;
        manager_frame(&ctx, &mut app, vec![]);
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("connection-search")));
        manager_frame(&ctx, &mut app, vec![]);
        let key = |key| vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }];
        manager_frame(&ctx, &mut app, key(egui::Key::ArrowDown));
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, ids[0]);
        manager_frame(&ctx, &mut app, key(egui::Key::ArrowDown));
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, ids[1]);
        manager_frame(&ctx, &mut app, key(egui::Key::ArrowUp));
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, ids[0]);
        app.connection_manager.search = "Gamma".into();
        manager_frame(&ctx, &mut app, key(egui::Key::ArrowDown));
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, ids[2]);
        app.connection_manager.draft.as_mut().unwrap().name = "Unsaved".into();
        app.connection_manager.search.clear();
        manager_frame(&ctx, &mut app, key(egui::Key::ArrowUp));
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, ids[2]);
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().name, "Unsaved");
        assert!(app.connection_manager.error.as_ref().unwrap().contains("Save or discard"));
        assert!(app.window_requests.is_empty());
        assert!(ctx.memory(|m| m.has_focus(egui::Id::new("connection-search"))));
    }
    #[test]
    fn selected_connection_menu_opens_from_keyboard_search_focus() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.connection_action(Action::New(true)).unwrap();
        app.connection_manager.draft.as_mut().unwrap().name = "Keyboard menu".into();
        app.connection_action(Action::Save(false)).unwrap();
        app.connections = true;
        manager_frame(&ctx, &mut app, vec![]);
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("connection-search")));
        manager_frame(&ctx, &mut app, vec![egui::Event::Key {
            key: egui::Key::F10, physical_key: None, pressed: true,
            repeat: false, modifiers: egui::Modifiers::SHIFT,
        }]);
        let output = manager_frame(&ctx, &mut app, vec![]);
        assert!(painted_text(&output, "Move to group ⏵").is_some());
        assert!(painted_text(&output, "Duplicate").is_some());
        assert!(egui::Popup::is_any_open(&ctx));
        assert!(app.take_window_requests().is_empty());
        manager_frame(&ctx, &mut app, vec![egui::Event::Key {
            key: egui::Key::Escape, physical_key: None, pressed: true,
            repeat: false, modifiers: egui::Modifiers::NONE,
        }]);
        assert!(!egui::Popup::is_any_open(&ctx));
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("connection-search")));
        manager_frame(&ctx, &mut app, vec![egui::Event::Key {
            key: egui::Key::F10, physical_key: None, pressed: true,
            repeat: false, modifiers: egui::Modifiers::SHIFT,
        }]);
        manager_frame(&ctx, &mut app, vec![]);
        manager_frame(&ctx, &mut app, vec![egui::Event::Key {
            key: egui::Key::Enter, physical_key: None, pressed: true,
            repeat: false, modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(app.prefs.saved_connections.profiles.len(), 2, "Enter must activate the focused Duplicate action");
        assert!(app.take_window_requests().is_empty());
    }

    #[test]
    fn keyboard_menu_can_move_profile_to_another_group() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.prefs.saved_connections.add_group("First destination".into()).unwrap();
        let group = app.prefs.saved_connections.add_group("Destination".into()).unwrap();
        app.connection_action(Action::New(true)).unwrap();
        app.connection_manager.draft.as_mut().unwrap().name = "Keyboard move".into();
        app.connection_action(Action::Save(false)).unwrap();
        let id = app.connection_manager.draft.as_ref().unwrap().id;
        app.connections = true;
        manager_frame(&ctx, &mut app, vec![]);
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("connection-search")));
        let key = |key, modifiers| vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }];
        manager_frame(&ctx, &mut app, key(egui::Key::F10, egui::Modifiers::SHIFT));
        manager_frame(&ctx, &mut app, vec![]);
        manager_frame(&ctx, &mut app, key(egui::Key::Enter, egui::Modifiers::NONE));
        manager_frame(&ctx, &mut app, vec![]);
        manager_frame(&ctx, &mut app, key(egui::Key::ArrowDown, egui::Modifiers::NONE));
        manager_frame(&ctx, &mut app, key(egui::Key::Enter, egui::Modifiers::NONE));
        assert_eq!(app.prefs.saved_connections.profile(id).unwrap().group, Some(group));
        assert_eq!(app.prefs.saved_connections.profiles.len(), 1);
        assert!(app.take_window_requests().is_empty());
    }

    #[test]
    fn context_menu_moves_preserve_profiles_without_connecting() {
        let ctx = egui::Context::default();
        let mut app = app();
        let first = app.prefs.saved_connections.add_group("First group".into()).unwrap();
        let second = app.prefs.saved_connections.add_group("Second group".into()).unwrap();
        let mut ids = Vec::new();
        for name in ["First profile", "Second profile"] {
            app.connection_action(Action::New(true)).unwrap();
            let draft = app.connection_manager.draft.as_mut().unwrap();
            draft.name = name.into();
            draft.group = Some(first);
            app.connection_action(Action::Save(false)).unwrap();
            ids.push(app.connection_manager.draft.as_ref().unwrap().id);
        }
        app.connection_manager.draft = None;
        app.connections = true;
        let _ = manager_frame(&ctx, &mut app, vec![]);
        for label in ["First group", "First profile"] {
            let output = manager_frame(&ctx, &mut app, vec![]);
            let target = painted_text(&output, label).unwrap();
            manager_click(&ctx, &mut app, target, egui::PointerButton::Secondary);
            let output = manager_frame(&ctx, &mut app, vec![]);
            let down = painted_text(&output, "Move down").unwrap();
            manager_click(&ctx, &mut app, down, egui::PointerButton::Primary);
        }
        assert_eq!(app.prefs.saved_connections.groups[0].id, second);
        assert_eq!(app.prefs.saved_connections.in_group(Some(first)).map(|p| p.id).collect::<Vec<_>>(), [ids[1], ids[0]]);
        let output = manager_frame(&ctx, &mut app, vec![]);
        let target = painted_text(&output, "First profile").unwrap();
        manager_click(&ctx, &mut app, target, egui::PointerButton::Secondary);
        let output = manager_frame(&ctx, &mut app, vec![]);
        let menu = painted_text(&output, "Move to group ⏵").unwrap();
        manager_click(&ctx, &mut app, menu, egui::PointerButton::Primary);
        let mut output = manager_frame(&ctx, &mut app, vec![]);
        // Inspect the popup layer before the same label in the background list.
        output.shapes.reverse();
        let destination = painted_text(&output, "Ungrouped").unwrap();
        manager_click(&ctx, &mut app, destination, egui::PointerButton::Primary);
        assert_eq!(app.prefs.saved_connections.profile(ids[0]).unwrap().group, None);
        assert_eq!(app.prefs.saved_connections.profiles.len(), 2);
        assert!(app.take_window_requests().is_empty());
        let restored: crate::connection_profiles::ConnectionProfiles = serde_json::from_str(&serde_json::to_string(&app.prefs.saved_connections).unwrap()).unwrap();
        assert_eq!(restored.groups[0].id, second);
        assert_eq!(restored.profile(ids[0]).unwrap().group, None);
    }

    #[test]
    fn secondary_click_menus_duplicate_rows_and_rename_groups_with_and_without_search() {
        for search in ["", "menu"] {
            let ctx = egui::Context::default();
            let mut app = app();
            let group = app
                .prefs
                .saved_connections
                .add_group("Menu group".into())
                .unwrap();
            app.connection_action(Action::New(true)).unwrap();
            app.connection_manager.draft.as_mut().unwrap().name = "Menu profile".into();
            app.connection_manager.draft.as_mut().unwrap().group = Some(group);
            app.connection_action(Action::Save(false)).unwrap();
            app.connection_manager.draft = None;
            app.connection_manager.search = search.into();
            app.connections = true;
            let _ = manager_frame(&ctx, &mut app, vec![]);
            let output = manager_frame(&ctx, &mut app, vec![]);
            let row = painted_text(&output, "Menu profile").unwrap();
            manager_click(&ctx, &mut app, row, egui::PointerButton::Secondary);
            let original_id = app.prefs.saved_connections.profiles[0].id;
            assert_eq!(app.connection_manager.selection, Some(ListSelection::Profile(original_id)));
            let output = manager_frame(&ctx, &mut app, vec![]);
            let duplicate = painted_text(&output, "Duplicate")
                .expect("secondary row click must expose Duplicate");
            manager_click(&ctx, &mut app, duplicate, egui::PointerButton::Primary);
            assert_eq!(app.prefs.saved_connections.profiles.len(), 2);
            assert_eq!(
                app.connection_manager.draft.as_ref().unwrap().name,
                "Menu profile copy"
            );
            let output = manager_frame(&ctx, &mut app, vec![]);
            let header = painted_text(&output, "Menu group").unwrap();
            manager_click(&ctx, &mut app, header, egui::PointerButton::Primary);
            assert_eq!(app.connection_manager.selection, Some(ListSelection::Group(Some(group))));
            assert!(!app.connection_manager.collapsed_groups.contains(&Some(group)));
            manager_click(&ctx, &mut app, header, egui::PointerButton::Secondary);
            assert_eq!(app.connection_manager.selection, Some(ListSelection::Group(Some(group))));
            let output = manager_frame(&ctx, &mut app, vec![]);
            let rename = painted_text(&output, "Rename group")
                .expect("secondary header click must expose Rename group");
            manager_click(&ctx, &mut app, rename, egui::PointerButton::Primary);
            assert_eq!(
                app.connection_manager
                    .rename_group
                    .as_ref()
                    .map(|(id, _)| *id),
                Some(group)
            );
        }
    }
    #[test]
    fn cluster_seed_form_keeps_actions_visible_and_ports_independent() {
        for count in [0, 7] {
            let ctx = egui::Context::default();
            let mut app = app();
            app.connection_action(Action::NewRedis).unwrap();
            app.connections = true;
            if let ConnectionKind::Redis(settings) = &mut app.connection_manager.draft.as_mut().unwrap().connection {
                settings.cluster = true;
                settings.cluster_seeds = (0..count).map(|index| crate::redis_settings::SentinelSeed { host: format!("seed-{index}.example.test"), port: 6379 + index as u16 }).collect();
            }
            for _ in 0..5 { let _ = manager_frame(&ctx, &mut app, vec![]); }
            let output = manager_frame(&ctx, &mut app, vec![]);
            for label in ["Cluster", "Test", "Connect"] { assert!(painted_text(&output, label).is_some(), "missing {label}"); }
            let (content, rect) = ctx.data(|data| data.get_temp::<(egui::Vec2, egui::Rect)>(egui::Id::new("connection-form-geometry"))).unwrap();
            assert!(content.x <= rect.width() + 1.0);
            let ConnectionKind::Redis(settings) = &app.connection_manager.draft.as_ref().unwrap().connection else { panic!() };
            for (index, seed) in settings.cluster_seeds.iter().enumerate() { assert_eq!(seed.port, 6379 + index as u16); }
        }
    }
    #[test]
    fn sentinel_form_keeps_actions_visible_and_seed_ports_independent() {
        for count in [1, 8] {
            let ctx = egui::Context::default();
            let mut app = app();
            app.connection_action(Action::NewRedis).unwrap();
            app.connections = true;
            if let ConnectionKind::Redis(settings) = &mut app.connection_manager.draft.as_mut().unwrap().connection {
                settings.sentinel = Some(crate::redis_settings::Sentinel { seeds: (0..count).map(|index| crate::redis_settings::SentinelSeed { host: format!("sentinel-{index}.example.test"), port: 26379 + index as u16 }).collect(), ..Default::default() });
            }
            for _ in 0..5 { let _ = manager_frame(&ctx, &mut app, vec![]); }
            let output = manager_frame(&ctx, &mut app, vec![]);
            for label in ["Sentinel discovery", "Service", "Test", "Connect"] {
                assert!(painted_text(&output, label).is_some(), "missing {label}");
            }
            let (content, rect) = ctx.data(|data| data.get_temp::<(egui::Vec2, egui::Rect)>(egui::Id::new("connection-form-geometry"))).unwrap();
            assert!(content.x <= rect.width() + 1.0, "horizontal overflow: {content:?} {rect:?}");
            let ConnectionKind::Redis(settings) = &app.connection_manager.draft.as_ref().unwrap().connection else { panic!() };
            for (index, seed) in settings.sentinel.as_ref().unwrap().seeds.iter().enumerate() { assert_eq!(seed.port, 26379 + index as u16); }
        }
    }
    #[test]
    fn mysql_forms_render_transport_settings_and_fit_the_dialog() {
        for maria in [false, true] {
            let ctx = egui::Context::default();
            let mut app = app();
            app.connection_action(Action::NewMysql(maria)).unwrap();
            app.connections = true;
            let mut output = None;
            for _ in 0..5 {
                output = Some(ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 952.0))),
                    ..Default::default()
                }, |ctx| app.connections_window(ctx)));
            }
            let output = output.unwrap();
            assert!(painted_text(&output, "Remember password").is_none());
            for label in ["CA file", "Connect timeout", "Read timeout", "Test", "Connect"] {
                assert!(painted_text(&output, label).is_some(), "missing {label}");
            }
            let (content, rect) = ctx.data(|data| data.get_temp::<(egui::Vec2, egui::Rect)>(egui::Id::new("connection-form-geometry"))).unwrap();
            assert!(content.y <= rect.height() + 1.0, "form unexpectedly overflows: {content:?} {rect:?}");
        }
    }
    #[test]
    fn certificate_picker_routes_database_and_sentinel_paths_independently() {
        let mut root_app = app();
        root_app.connection_action(Action::NewRedis).unwrap();
        let manager = &mut root_app.connection_manager;
        let ConnectionKind::Redis(settings) = &mut manager.draft.as_mut().unwrap().connection else { unreachable!() };
        settings.sentinel = Some(Default::default());
        let fields = [ProfileFile::Ca, ProfileFile::ClientCertificate, ProfileFile::ClientKey,
            ProfileFile::SentinelCa, ProfileFile::SentinelCertificate, ProfileFile::SentinelKey];
        for (index, field) in fields.into_iter().enumerate() {
            manager.set_path(manager.generation, field, format!("/certificates/東京 {index}.pem").into());
        }
        let before = manager.draft.clone();
        for field in fields {
            manager.set_path(manager.generation.wrapping_add(1), field, "/stale.pem".into());
        }
        assert_eq!(manager.draft, before);
        let ConnectionKind::Redis(settings) = &manager.draft.as_ref().unwrap().connection else { unreachable!() };
        let sentinel = settings.sentinel.as_ref().unwrap();
        for (index, path) in [&settings.root_certificate, &settings.client_certificate, &settings.client_key,
            &sentinel.root_certificate, &sentinel.client_certificate, &sentinel.client_key].into_iter().enumerate() {
            assert_eq!(path.as_ref().unwrap(), &PathBuf::from(format!("/certificates/東京 {index}.pem")));
        }
        let ConnectionKind::Redis(settings) = &mut manager.draft.as_mut().unwrap().connection else { unreachable!() };
        settings.sentinel = None;
        manager.set_path(manager.generation, ProfileFile::SentinelCa, "/late-sentinel.pem".into());
        let ConnectionKind::Redis(settings) = &manager.draft.as_ref().unwrap().connection else { unreachable!() };
        assert!(settings.sentinel.is_none());
        assert_eq!(settings.root_certificate.as_ref().unwrap(), &PathBuf::from("/certificates/東京 0.pem"));
        for maria in [false, true] {
            let mut app = app();
            app.connection_action(Action::NewMysql(maria)).unwrap();
            let manager = &mut app.connection_manager;
            manager.set_path(manager.generation, ProfileFile::Ca, "/mysql/ca.pem".into());
            let (ConnectionKind::Mysql(config) | ConnectionKind::MariaDb(config)) = &manager.draft.as_ref().unwrap().connection else { unreachable!() };
            assert_eq!(config.root_certificate.as_deref(), Some(std::path::Path::new("/mysql/ca.pem")));
        }
    }

    #[test]
    #[ignore = "manual certificate path interaction CPU benchmark; excludes native dialog"]
    fn certificate_path_interaction_frame_benchmark() {
        for width in [360.0, 620.0] {
            let ctx = egui::Context::default();
            let mut path = Some(PathBuf::from("/certificates/client.pem"));
            let mut button = None;
            let mut requests = 0;
            let mut samples = Vec::new();
            for frame in 0..180 {
                let phase = frame % 4;
                let mut events = Vec::new();
                if let Some(pos) = button {
                    events.push(egui::Event::PointerMoved(pos));
                    if phase == 0 || phase == 1 {
                        events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary,
                            pressed: phase == 0, modifiers: egui::Modifiers::NONE });
                    }
                }
                let mut pick = None;
                let start = Instant::now();
                let output = ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 120.0))),
                    time: Some(frame as f64 / 120.0 + if frame >= 100 { 30.0 } else { 0.0 }),
                    events, ..Default::default()
                }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| {
                    form_path(ui, "Certificate PEM", &mut path, ProfileFile::ClientCertificate, &mut pick);
                }); });
                let position = painted_text(&output, "Browse…");
                let _ = ctx.tessellate(output.shapes, output.pixels_per_point);
                if frame >= 20 { samples.push(start.elapsed().as_secs_f64() * 1000.0); }
                if position.is_some() { button = position; }
                if pick.is_some() {
                    requests += 1;
                    // Alternate a cancelled picker (no mutation) and a selected file.
                    if requests % 2 == 0 { path = Some(format!("/certificates/client {requests}.pem").into()); }
                }
            }
            assert!(requests >= 40);
            samples.sort_by(f64::total_cmp);
            crate::ui_benchmark::report(&format!("connection/certificate-picker/{width}"), &samples);
        }
    }

    #[test]
    fn browse_keeps_path_until_a_file_is_selected_and_fits_compact_rows() {
        for width in [360.0, 620.0] {
            let ctx = egui::Context::default();
            let original = Some(PathBuf::from(format!("/certificates/{}/client.pem", "long folder ".repeat(20))));
            let mut path = original.clone();
            let mut pick = None;
            let mut output = None;
            for _ in 0..3 {
                output = Some(ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 120.0))),
                    ..Default::default()
                }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| {
                    form_path(ui, "CA file", &mut path, ProfileFile::Ca, &mut pick);
                    assert!(ui.min_rect().right() <= width);
                }); }));
            }
            let position = painted_text(&output.unwrap(), "Browse…").unwrap();
            for pressed in [true, false] {
                let _ = ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 120.0))),
                    events: vec![egui::Event::PointerMoved(position), egui::Event::PointerButton {
                        pos: position, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
                    }], ..Default::default()
                }, |ctx| { egui::CentralPanel::default().show(ctx, |ui| {
                    form_path(ui, "CA file", &mut path, ProfileFile::Ca, &mut pick);
                }); });
            }
            assert_eq!(pick, Some(ProfileFile::Ca));
            assert_eq!(path, original, "opening or cancelling the picker must retain the typed path");
        }
    }

    #[test]
    fn mysql_ssh_forms_show_gateway_and_accept_key_picker() {
        for maria in [false,true] {
            let ctx = egui::Context::default();
            let mut app = app();
            app.connection_action(Action::NewMysql(maria)).unwrap();
            let draft = app.connection_manager.draft.as_mut().unwrap();
            let (ConnectionKind::Mysql(config) | ConnectionKind::MariaDb(config)) = &mut draft.connection else { unreachable!() };
            config.ssh = Some(SshOptions { host:"gateway".into(),..Default::default() });
            let generation = app.connection_manager.generation;
            app.connection_manager.set_path(generation,ProfileFile::SshKey,"/keys/client".into());
            let draft = app.connection_manager.draft.as_ref().unwrap();
            let (ConnectionKind::Mysql(config) | ConnectionKind::MariaDb(config)) = &draft.connection else { unreachable!() };
            assert_eq!(config.ssh.as_ref().unwrap().identity_file.as_deref(),Some(std::path::Path::new("/keys/client")));
            app.connections = true;
            let mut output = None;
            for _ in 0..5 {
                output = Some(ctx.run(egui::RawInput { screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1440.0,1200.0))),..Default::default() },|ctx|app.connections_window(ctx)));
            }
            let output = output.unwrap();
            for label in ["SSH gateway","Use SSH config","Choose key…","Connect","Test"] {
                assert!(painted_text(&output,label).is_some(),"missing {label}");
            }
        }
    }

    #[test]
    fn redis_security_fields_preserve_paths_and_actions_in_compact_form() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.connection_action(Action::NewRedis).unwrap();
        app.connections = true;
        app.child_window = false;
        let ConnectionKind::Redis(settings) = &mut app.connection_manager.draft.as_mut().unwrap().connection else { unreachable!() };
        settings.client_certificate = Some("/certificates/client.pem".into());
        settings.client_key = Some("/certificates/client-key.pem".into());
        settings.ssh = Some(SshOptions { host: "gateway.example.test".into(), ..Default::default() });
        let mut labels = std::collections::HashSet::new();
        for frame in 0..30 {
            let output = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 760.0))),
                time: Some(frame as f64 / 60.0),
                events: if frame >= 8 { vec![
                    egui::Event::PointerMoved(egui::pos2(800.0, 500.0)),
                    egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -80.0), modifiers: egui::Modifiers::NONE },
                ] } else { vec![] },
                ..Default::default()
            }, |ctx| app.connections_window(ctx));
            for label in ["Certificate PEM", "Private key PEM", "SSH gateway", "Use SSH config", "Choose key…", "Save", "Test", "Connect"] {
                if painted_text(&output, label).is_some() { labels.insert(label); }
            }
        }
        assert_eq!(labels.len(), 8, "missing controls: {labels:?}");
        let generation = app.connection_manager.generation;
        app.connection_manager.set_path(generation, ProfileFile::SshKey, "/keys/ssh-client".into());
        let ConnectionKind::Redis(settings) = &app.connection_manager.draft.as_ref().unwrap().connection else { unreachable!() };
        assert_eq!(settings.ssh.as_ref().unwrap().identity_file.as_deref(), Some(std::path::Path::new("/keys/ssh-client")));
        assert_eq!(settings.client_certificate.as_deref(), Some(std::path::Path::new("/certificates/client.pem")));
        assert_eq!(settings.client_key.as_deref(), Some(std::path::Path::new("/certificates/client-key.pem")));
    }

    #[test]
    fn expanded_ssh_fits_and_config_toggle_preserves_overrides() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.connection_action(Action::New(true)).unwrap();
        if let ConnectionKind::Postgres(config) =
            &mut app.connection_manager.draft.as_mut().unwrap().connection
        {
            config.ssh = Some(SshOptions::default());
        }
        app.connections = true;
        let mut output = None;
        for _ in 0..5 {
            output = Some(ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 952.0),
                    )),
                    ..Default::default()
                },
                |ctx| app.connections_window(ctx),
            ));
        }
        let (content, rect) = ctx
            .data(|data| {
                data.get_temp::<(egui::Vec2, egui::Rect)>(egui::Id::new("connection-form-geometry"))
            })
            .unwrap();
        assert!(
            content.y <= rect.height() + 1.0,
            "expanded form needs scroll: {content:?} {rect:?}"
        );
        assert!(painted_text(&output.unwrap(), "Use SSH config").is_some());
        let generation = app.connection_manager.generation;
        // Only a completed picker changes authentication. No callback on cancel leaves it intact.
        app.connection_manager
            .set_path(generation, ProfileFile::SshKey, "/tmp/test-key".into());
        let ConnectionKind::Postgres(config) =
            &app.connection_manager.draft.as_ref().unwrap().connection
        else {
            panic!()
        };
        assert_eq!(
            config.ssh.as_ref().unwrap().identity_file,
            Some(PathBuf::from("/tmp/test-key"))
        );
        let output = manager_frame(&ctx, &mut app, vec![]);
        let checkbox = painted_text(&output, "Use SSH config").unwrap();
        manager_click(&ctx, &mut app, checkbox, egui::PointerButton::Primary);
        let ConnectionKind::Postgres(config) =
            &app.connection_manager.draft.as_ref().unwrap().connection
        else {
            panic!()
        };
        assert_eq!(config.ssh.as_ref().unwrap().identity_file, Some(PathBuf::from("/tmp/test-key")));
        assert!(config.ssh.as_ref().unwrap().ignore_config);
        assert_eq!(config.ssh.as_ref().unwrap().port, 0);
        assert!(config.ssh.as_ref().unwrap().user.is_empty());
        let output = manager_frame(&ctx, &mut app, vec![]);
        let checkbox = painted_text(&output, "Use SSH config").unwrap();
        manager_click(&ctx, &mut app, checkbox, egui::PointerButton::Primary);
        let ConnectionKind::Postgres(config) = &app.connection_manager.draft.as_ref().unwrap().connection else { panic!() };
        assert_eq!(config.ssh.as_ref().unwrap().identity_file, Some(PathBuf::from("/tmp/test-key")));
    }

    #[test]
    fn compact_connection_form_keeps_actions_visible_with_ssh_and_search() {
        for dark in [false, true] {
            let ctx = egui::Context::default();
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            let mut app = app();
            app.connection_action(Action::New(true)).unwrap();
            app.connection_manager.draft.as_mut().unwrap().name = "Compact profile".into();
            if let ConnectionKind::Postgres(config) =
                &mut app.connection_manager.draft.as_mut().unwrap().connection
            {
                config.ssh = Some(SshOptions::default());
            }
            app.connection_manager.search = "compact".into();
            app.connections = true;
            let mut baseline = 0.0;
            for frame in 0..30 {
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1000.0, 650.0),
                        )),
                        ..Default::default()
                    },
                    |ctx| app.connections_window(ctx),
                );
                let rect = ctx
                    .data(|data| {
                        data.get_temp::<egui::Rect>(egui::Id::new("connection-manager-geometry"))
                    })
                    .unwrap();
                if frame == 3 {
                    baseline = rect.width();
                }
                if frame > 3 {
                    let (content, inner) = ctx
                        .data(|data| {
                            data.get_temp::<(egui::Vec2, egui::Rect)>(egui::Id::new(
                                "connection-form-geometry",
                            ))
                        })
                        .unwrap();
                    assert!(
                        content.y > inner.height(),
                        "small screen should scroll expanded SSH"
                    );
                    assert!(
                        content.x <= inner.width() + 1.0,
                        "form fields exceed reserved scrollbar gutter: {content:?} {inner:?}"
                    );
                    assert!(rect.width() <= baseline + 1.0);
                    for label in ["Discard", "Save", "Connect"] {
                        let pos = painted_text(&output, label)
                            .expect("fixed form action must be painted");
                        assert!(pos.y < 650.0 && pos.x < 1000.0, "{label} clipped: {pos:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn repeated_search_layout_does_not_expand_the_connection_window() {
        let ctx = egui::Context::default();
        let mut app = app();
        app.connection_action(Action::New(true)).unwrap();
        app.connection_manager.draft.as_mut().unwrap().name = "Search profile".into();
        app.connection_action(Action::Save(false)).unwrap();
        app.connections = true;
        for _ in 0..3 {
            let _ = manager_frame(&ctx, &mut app, vec![]);
        }
        let baseline = ctx
            .data(|data| data.get_temp::<egui::Rect>(egui::Id::new("connection-manager-geometry")))
            .unwrap()
            .width();
        let form_left = ctx.data(|data| data.get_temp::<(egui::Vec2, egui::Rect)>(
            egui::Id::new("connection-form-geometry"))).unwrap().1.left();
        for search in [
            "search".to_owned(),
            "very long query ".repeat(50),
            String::new(),
        ] {
            app.connection_manager.search = search;
            for _ in 0..20 {
                let output = manager_frame(&ctx, &mut app, vec![]);
                let footer = painted_text(&output, "New group").expect("connection controls visible");
                assert!(footer.y > 840.0 && footer.y < 900.0,
                    "connection controls should stay at the bottom: {footer:?}");
                let width = ctx
                    .data(|data| {
                        data.get_temp::<egui::Rect>(egui::Id::new("connection-manager-geometry"))
                    })
                    .unwrap()
                    .width();
                let left = ctx.data(|data| data.get_temp::<(egui::Vec2, egui::Rect)>(
                    egui::Id::new("connection-form-geometry"))).unwrap().1.left();
                assert!((left - form_left).abs() <= 1.0,
                    "search moved the form from {form_left} to {left}");
                assert!(
                    width <= baseline + 1.0,
                    "search grew window from {baseline} to {width}"
                );
            }
        }
    }
    #[test]
    fn duplicate_is_saved_without_connecting_clears_password_and_preserves_dirty_forms() {
        let mut app = app();
        app.connection_action(Action::New(true)).unwrap();
        app.connection_manager.draft.as_mut().unwrap().name = "Source".into();
        app.connection_action(Action::Save(false)).unwrap();
        let source = app.connection_manager.draft.as_ref().unwrap().id;
        let original_label = app.label.clone();
        app.connection_manager.password = "EPHEMERAL_DUPLICATE_PASSWORD".into();
        app.connection_manager.search = "source".into();
        app.connection_action(Action::Duplicate(source)).unwrap();
        let copy = app.connection_manager.draft.as_ref().unwrap();
        let copy_id = copy.id;
        assert_ne!(source, copy_id);
        assert_eq!(copy.name, "Source copy");
        assert_eq!(app.prefs.saved_connections.profile(copy_id), Some(copy));
        assert!(app.connection_manager.password.is_empty());
        assert_eq!(app.label, original_label);
        assert!(app.pending.is_none());
        assert_eq!(app.connection_manager.search, "source");
        app.connection_manager.draft.as_mut().unwrap().name = "Unfinished change".into();
        app.connection_manager.password = "KEEP_UNTIL_DISCARD".into();
        assert!(app.connection_action(Action::Duplicate(source)).is_err());
        assert_eq!(app.prefs.saved_connections.profiles.len(), 2);
        assert_eq!(
            app.connection_manager.draft.as_ref().unwrap().name,
            "Unfinished change"
        );
        assert_eq!(app.connection_manager.password, "KEEP_UNTIL_DISCARD");
        let mut storage = Storage::default();
        app.save_with_window_documents(&mut storage, vec![]);
        assert!(!storage.0["workspace"].contains("EPHEMERAL_DUPLICATE_PASSWORD"));
        assert!(!storage.0["workspace"].contains("KEEP_UNTIL_DISCARD"));
        let restored: Preferences = eframe::get_value(&storage, "workspace").unwrap();
        assert_eq!(
            restored.saved_connections.profile(copy_id).unwrap().name,
            "Source copy"
        );
    }
    #[test]
    fn filtering_preserves_draft_password_order_and_blocks_reorder() {
        let mut app = app();
        let group = app
            .prefs
            .saved_connections
            .add_group("Group".into())
            .unwrap();
        for name in ["One", "Two", "Three"] {
            app.connection_action(Action::New(true)).unwrap();
            app.connection_manager.draft.as_mut().unwrap().name = name.into();
            app.connection_manager.draft.as_mut().unwrap().group = Some(group);
            app.connection_action(Action::Save(false)).unwrap();
        }
        let original = app.prefs.saved_connections.profiles.clone();
        app.connection_manager.draft.as_mut().unwrap().name = "Still editing".into();
        app.connection_manager.password = "SEARCH_IS_NOT_CREDENTIAL_SEARCH".into();
        let draft = app.connection_manager.draft.clone();
        app.connection_manager.search = "tWo".into();
        assert_eq!(
            app.prefs
                .saved_connections
                .matching_profiles(&app.connection_manager.search),
            vec![original[1].id]
        );
        assert!(
            app.connection_action(Action::Move(original[2].id, Some(group), 0))
                .is_err()
        );
        assert!(app.connection_action(Action::MoveGroup(group, 0)).is_err());
        app.connection_manager.search.clear();
        assert_eq!(
            app.prefs.saved_connections.matching_profiles(""),
            original
                .iter()
                .map(|profile| profile.id)
                .collect::<Vec<_>>()
        );
        assert_eq!(app.prefs.saved_connections.profiles, original);
        assert_eq!(app.connection_manager.draft, draft);
        assert_eq!(
            app.connection_manager.password,
            "SEARCH_IS_NOT_CREDENTIAL_SEARCH"
        );
        assert!(
            app.prefs
                .saved_connections
                .matching_profiles("SEARCH_IS_NOT_CREDENTIAL_SEARCH")
                .is_empty()
        );
    }
    #[test]
    fn active_profile_reveal_uses_identity_and_preserves_unfinished_forms() {
        let mut app = app();
        let connection = ConnectionKind::SQLite { path: PathBuf::from("same.sqlite") };
        let first = app.prefs.saved_connections.add_profile(Profile::draft("First".into(), connection.clone())).unwrap();
        let mut second = Profile::draft("Second".into(), connection);
        let group = app.prefs.saved_connections.add_group("Servers".into()).unwrap();
        second.group = Some(group);
        let second = app.prefs.saved_connections.add_profile(second).unwrap();
        app.connection_manager.select(app.prefs.saved_connections.profile(first).unwrap().clone());
        app.connection_manager.search = "hidden".into();
        app.connection_manager.collapsed_groups.insert(Some(group));
        app.select_manager_profile(Some(second));
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, second);
        assert!(app.connection_manager.search.is_empty());
        assert!(!app.connection_manager.collapsed_groups.contains(&Some(group)));
        assert_eq!(app.connection_manager.scroll_to_profile, Some(second));
        assert!(app.window_requests.is_empty());

        app.connection_manager.draft.as_mut().unwrap().name = "Unfinished".into();
        app.select_manager_profile(Some(first));
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().name, "Unfinished");
        assert!(app.connection_manager.error.as_ref().unwrap().contains("Save or discard"));
        app.select_manager_profile(Some(second));
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().name, "Unfinished");
        app.connection_manager.select(app.prefs.saved_connections.profile(second).unwrap().clone());
        app.connection_manager.password = "session-only".into();
        app.select_manager_profile(Some(first));
        assert_eq!(app.connection_manager.password, "session-only");
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, second);
        app.select_manager_profile(None);
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, second);
        app.select_manager_profile(Some(ProfileId(u64::MAX)));
        assert!(app.connection_manager.error.as_ref().unwrap().contains("removed"));
        assert_eq!(app.connection_manager.draft.as_ref().unwrap().id, second);
        assert!(app.pending.is_none());
    }

    #[test]
    fn same_endpoint_profiles_keep_identity_styles_and_failed_connect_preserves_active_session() {
        fn settle(app: &mut Rustable) {
            let deadline = Instant::now() + std::time::Duration::from_secs(5);
            while app.pending.is_some() && Instant::now() < deadline {
                app.poll();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(app.pending.is_none());
        }
        let mut root = app();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("shared.sqlite");
        rusqlite::Connection::open(&path).unwrap();
        let mut a = Profile::draft(
            "Production alias".into(),
            ConnectionKind::SQLite { path: path.clone() },
        );
        a.environment = "Production".into();
        a.color = [190, 20, 30];
        a.id = root.prefs.saved_connections.add_profile(a.clone()).unwrap();
        let mut b = Profile::draft(
            "Development alias".into(),
            ConnectionKind::SQLite { path: path.clone() },
        );
        b.environment = "Development".into();
        b.color = [20, 40, 190];
        b.id = root.prefs.saved_connections.add_profile(b.clone()).unwrap();
        root.prefs.connection_styles.insert(
            path.display().to_string(),
            ConnectionStyle {
                environment: "Legacy fallback".into(),
                color: [1, 2, 3],
            },
        );
        root.connection_manager.select(a.clone());
        connect_saved_test_session(&mut root);
        settle(&mut root);
        assert_eq!(root.active_profile.as_ref().unwrap().id, a.id);
        assert_eq!(root.active_connection_name(), "Production alias");
        assert_eq!(root.active_connection_style().color, a.color);
        root.connection_manager.select(b.clone());
        root.connection_action(Action::OpenWindow).unwrap();
        assert_eq!(root.active_connection_style().environment, "Production");
        let request = root.take_window_requests().pop().unwrap();
        let mut child = root.new_window(&egui::Context::default(), request);
        settle(&mut child);
        assert_eq!(child.active_profile.as_ref().unwrap().id, b.id);
        assert_eq!(child.active_connection_name(), "Development alias");
        assert_eq!(child.active_connection_style().color, b.color);
        root.connection_manager.draft.as_mut().unwrap().name = "Renamed development".into();
        root.connection_manager.draft.as_mut().unwrap().color = [30, 200, 40];
        root.connection_action(Action::Save(false)).unwrap();
        root.sync_window_profile(&mut child);
        assert_eq!(child.active_connection_name(), "Renamed development");
        assert_eq!(child.active_connection_style().color, [30, 200, 40]);
        assert_eq!(root.active_connection_name(), "Production alias");
        assert_eq!(root.active_connection_style().color, a.color);
        assert_eq!(
            root.prefs.connection_styles[&path.display().to_string()].environment,
            "Legacy fallback"
        );
        let mut storage = Storage::default();
        root.save_with_window_documents(&mut storage, vec![]);
        let prefs: Preferences = eframe::get_value(&storage, "workspace").unwrap();
        let mut restored = Rustable::with_preferences(&egui::Context::default(), prefs);
        settle(&mut restored);
        for (id, name, color) in [
            (a.id, "Production alias", a.color),
            (b.id, "Renamed development", [30, 200, 40]),
        ] {
            restored.connection_action(Action::Select(id)).unwrap();
            connect_saved_test_session(&mut restored);
            settle(&mut restored);
            assert_eq!(restored.active_profile.as_ref().unwrap().id, id);
            assert_eq!(restored.active_connection_name(), name);
            assert_eq!(restored.active_connection_style().color, color);
        }
        let mut failed = Profile::draft(
            "Cannot connect".into(),
            ConnectionKind::SQLite {
                path: directory.path().into(),
            },
        );
        failed.environment = "Wrong environment".into();
        root.connection_manager.select(failed);
        connect_saved_test_session(&mut root);
        assert_eq!(root.active_profile.as_ref().unwrap().id, a.id);
        settle(&mut root);
        assert!(root.error.is_some());
        assert_eq!(root.active_profile.as_ref().unwrap().id, a.id);
        assert_eq!(root.active_connection_name(), "Production alias");
        assert_eq!(root.active_connection_style().environment, "Production");
        // A failed reconnect of the same profile keeps the working endpoint and identity.
        root.connection_manager.select(a.clone());
        root.connection_manager.draft.as_mut().unwrap().connection = ConnectionKind::SQLite {
            path: directory.path().into(),
        };
        connect_saved_test_session(&mut root);
        settle(&mut root);
        assert!(root.error.is_some());
        assert_eq!(root.active_profile.as_ref().unwrap().id, a.id);
        assert_eq!(root.active_connection_style().color, a.color);
        assert_eq!(root.label, path.display().to_string());
        root.dispatch(
            Command::Open(Some(path.clone())),
            Pending::Connect(Some(path)),
        );
        settle(&mut root);
        assert!(root.active_profile.is_none());
        assert_eq!(
            root.active_connection_style().environment,
            "Legacy fallback"
        );
        // Removing a definition leaves its already-connected child accurately labeled.
        root.connection_action(Action::Delete(b.id)).unwrap();
        root.sync_window_profile(&mut child);
        assert_eq!(child.active_connection_name(), "Renamed development");
        assert_eq!(child.active_profile.as_ref().unwrap().id, b.id);
    }
    #[test]
    fn restored_profile_can_be_selected_by_clicking_its_draggable_row() {
        let mut original = app();
        original.connection_action(Action::New(true)).unwrap();
        original.connection_manager.draft.as_mut().unwrap().name = "Click restored profile".into();
        original.connection_action(Action::Save(false)).unwrap();
        let mut storage = Storage::default();
        original.save_with_window_documents(&mut storage, Vec::new());
        let ctx = egui::Context::default();
        let prefs = eframe::get_value(&storage, "workspace").unwrap();
        let mut restored = Rustable::with_preferences(&ctx, prefs);
        restored.connections = true;
        let frame = |app: &mut Rustable, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.connections_window(ctx),
            )
        };
        let _ = frame(&mut restored, vec![]);
        let output = frame(&mut restored, vec![]);
        fn position(shape: &egui::Shape) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == "Click restored profile" => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(position),
                _ => None,
            }
        }
        let point = output
            .shapes
            .iter()
            .find_map(|shape| position(&shape.shape))
            .expect("profile row painted");
        let _ = frame(
            &mut restored,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert!(restored.connection_manager.draft.is_none());
        let _ = frame(
            &mut restored,
            vec![egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(
            restored
                .connection_manager
                .draft
                .as_ref()
                .map(|profile| profile.name.as_str()),
            Some("Click restored profile")
        );
    }
    #[test]
    fn opening_new_window_queues_private_credentials_without_replacing_current_session() {
        let mut app = app();
        let original_label = app.label.clone();
        app.connection_action(Action::New(true)).unwrap();
        app.connection_manager.draft.as_mut().unwrap().name = "Separate session".into();
        app.connection_manager.password = "WINDOW_SECRET_ONLY".into();
        app.connection_action(Action::OpenWindow).unwrap();
        assert_eq!(app.label, original_label);
        assert!(app.pending.is_none());
        let requests = app.take_window_requests();
        assert_eq!(requests.len(), 1);
        assert!(
            matches!(&requests[0].connection, crate::session_windows::WindowConnection::Postgres(config) if config.password == "WINDOW_SECRET_ONLY")
        );
        assert!(app.take_window_requests().is_empty());
        app.connection_action(Action::Save(true)).unwrap();
        app.connection_action(Action::Save(true)).unwrap();
        let additional = app.take_window_requests();
        assert_eq!(
            additional.len(),
            2,
            "each Open creates a distinct native workspace request"
        );
        assert_eq!(
            additional[0].identity.as_ref().unwrap().id,
            additional[1].identity.as_ref().unwrap().id
        );
        assert!(app.pending.is_none(), "manager must never connect in place");
        let mut storage = Storage::default();
        app.save_with_window_documents(&mut storage, Vec::new());
        assert!(!storage.0["workspace"].contains("WINDOW_SECRET_ONLY"));
        assert_eq!(app.prefs.saved_connections.profiles.len(), 1);
    }
    #[test]
    fn saved_connection_survives_preferences_roundtrip_without_session_password() {
        let mut app = app();
        app.connection_action(Action::New(true)).unwrap();
        let draft = app.connection_manager.draft.as_mut().unwrap();
        draft.name = "Staging".into();
        draft.environment = "Staging".into();
        draft.color = [123, 45, 67];
        app.connection_manager.password = "NEVER_PERSIST_THIS".into();
        app.connection_action(Action::Save(false)).unwrap();
        let mut storage = Storage::default();
        eframe::set_value(&mut storage, "preferences", &app.prefs);
        assert!(!storage.0["preferences"].contains("NEVER_PERSIST_THIS"));
        let restored: Preferences = eframe::get_value(&storage, "preferences").unwrap();
        let profile = &restored.saved_connections.profiles[0];
        assert_eq!(profile.name, "Staging");
        assert_eq!(profile.environment, "Staging");
        assert_eq!(profile.color, [123, 45, 67]);
    }
    #[test]
    fn dirty_form_requires_explicit_discard_and_stale_file_dialog_cannot_modify_new_draft() {
        let mut app = app();
        app.connection_action(Action::New(false)).unwrap();
        let old_generation = app.connection_manager.generation;
        assert!(app.connection_action(Action::New(true)).is_err());
        app.connection_action(Action::Discard).unwrap();
        app.connection_action(Action::New(false)).unwrap();
        app.connection_manager
            .set_path(old_generation, ProfileFile::Sqlite, "/tmp/stale.sqlite".into());
        assert!(
            matches!(&app.connection_manager.draft.as_ref().unwrap().connection, ConnectionKind::SQLite { path } if path.as_os_str().is_empty())
        );
    }
    #[test]
    fn legacy_migration_runs_once_and_respects_saved_removal() {
        let mut prefs = Preferences {
            recent: vec!["/tmp/example.sqlite".into()],
            ..Default::default()
        };
        migrate_recent(&mut prefs);
        assert_eq!(prefs.saved_connections.profiles.len(), 1);
        let id = prefs.saved_connections.profiles[0].id;
        prefs.saved_connections.remove_profile(id).unwrap();
        migrate_recent(&mut prefs);
        assert!(prefs.saved_connections.profiles.is_empty());
    }
    #[test]
    fn refreshing_query_metadata_does_not_replay_sql_or_replace_results() {
        let mut app = app();
        app.view = View::Query;
        app.safe = false;
        app.tabs[app.tab].sql = "DROP TABLE customers;".into();
        let original = app.tabs[app.tab].grid.clone();
        app.refresh_current_view();
        assert!(matches!(app.pending, Some(Pending::Schema)));
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while app.pending.is_some() && Instant::now() < deadline {
            app.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(app.pending.is_none());
        assert!(app.objects.iter().any(|object| object.name == "customers"));
        assert!(Arc::ptr_eq(&original, &app.tabs[app.tab].grid));
        assert_eq!(app.tabs[app.tab].sql, "DROP TABLE customers;");
    }
}

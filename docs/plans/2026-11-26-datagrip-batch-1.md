# DataGrip parity, batch 1: pending changes, table editing, explorer tree

Spec: the user's requests of 2026-11-26 (no separate spec file):
- "Make sure the app has every feature like DataGrip (don't need multiple database
  support)". Batch 1 covers: DataGrip-style pending changes, Modify/Create table, table
  operations, and a database explorer tree. Later batches: query tools (EXPLAIN plan,
  parameters, transaction toggle), ER diagrams, schema compare.
- From the screenshot: the staged-changes panel stretched over the whole Index view and
  hid the index list; "why can't I delete 2 indexes at the same time"; "provide a
  different tab to see changes, not directly opening them, and one can view it".
- Primary target engine: MySQL/MariaDB (the user's database). PostgreSQL and SQLite must
  keep working; new structure features may be MySQL/MariaDB-only when other drivers lack
  them, with the UI disabled (and a hover reason) elsewhere.

## Global constraints (bind every task)
- Follow `AGENTS.md` and `docs/UI-STYLE-GUIDE.md`: reuse `crate::controls::primary_button`
  for the primary action and `crate::controls::BUTTON_HEIGHT`; plain buttons for
  Cancel/secondary; in destructive confirmations the safe choice (Cancel) is primary.
  Bounded rendering, no perpetual repaint, no database/network calls on the UI thread,
  no new dependencies.
- Nothing is executed without the user confirming the reviewed SQL. Previewing SQL never
  applies anything and never opens the apply confirmation by itself.
- Structure changes are reviewed and applied on their own (MySQL commits DDL at once);
  apply is disabled while other tables' or row edits are staged.
- An index edit is staged as `DropIndex` immediately followed by `CreateIndex` on the same
  table and is always shown and reverted as one change.
- MySQL/MariaDB structure SQL is generated in `src/db/mysql/structure.rs`: one atomic
  `ALTER TABLE` per table; identifiers via `quote`; literals via
  `::mysql::Value::as_sql(mode.no_backslash_escapes)`; column definitions restated from
  `SHOW CREATE TABLE` tokens. Extend that module rather than adding parallel code.
- Dialogs use `schema_dialog` / `schema_dialog_footer` (src/app.rs): centered, fixed width.
- TDD: write the failing test first and watch it fail. UI tests in
  `app::review_recovery_tests` reuse `panel_app` (waits for the startup command),
  `panel_frame` (fixed 60 fps time steps) and `click_text`; add helpers beside them.
- Commands (Git Bash): `export PATH="$HOME/.cargo/bin:$PATH"; cargo test --lib <filter>`.
  The whole suite `cargo test --lib` must stay green (baseline: 934 passed, 265 ignored).
  Never run tests against a real user database.
- Commit messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Task 1: Changes tab with SQL preview; fix the stretched panel layout
Files: src/app.rs (View enum ~363, `table_view_switch` ~8154, `Pending` ~370,
`Payload::Planned` handling ~1509, `staged_structure_panel`, `schema_dialog_footer`,
workspace view dispatch ~4136-4183, inspector ~3687-3702).
1. Add `View::Changes`; add `(View::Changes, "Changes", 72.0)` as the last segment of
   `table_view_switch`. Opening it must not fetch table details or data.
2. The Changes view shows the staged list (grouping, per-row Remove, Discard all,
   Review & apply…) for the current table. If the table also has staged row edits
   (InsertRow/DeleteRow/Cell), one weak line: "N row edits staged · review them from the
   Data view". Empty state: "No staged changes for this table."
3. Layout bug: every right-to-left footer inside a top-down Ui is allocated with a fixed
   height via `ui.allocate_ui_with_layout(egui::vec2(ui.available_width(),
   crate::controls::BUTTON_HEIGHT), egui::Layout::right_to_left(egui::Align::Center), …)`
   — in `staged_structure_panel` and `schema_dialog_footer`. Test: 1200×800 frame with 2
   staged changes → the "Review & apply…" text top is < 200px below the header text.
4. SQL preview: plain "Preview SQL" button dispatches `Command::Plan(<this table's
   structure changes>)` with new `Pending::PlanPreview`. On `Payload::Planned` for
   `PlanPreview` store `changes_preview: Option<(Vec<Change>, Vec<String>)>` (changes
   previewed + readable SQL via `crate::review_sql::readable_dialect`, as `review_sql`
   does) without setting `review` or calling `submit_changes`. Show it in a bounded,
   selectable monospace scroll area with a copy button only while the stored changes equal
   the current ones. Plan errors show inline. Tests: preview leaves `review` None and fills
   `changes_preview`; changing the staged list hides the stale preview.
5. Inspector in the Changes view: "Pending changes run only after you review and apply them."

## Task 2: Index view — multi-select drop, inline pending rows, revert, compact bar
Files: src/app.rs (`index_view`, `selected_index` usages, index inspector).
1. Plain click selects one; Ctrl/Cmd-click toggles; Shift-click selects a range.
   `selected_index` stays the anchor (inspector); add a set of selected indexes.
   "− Index" stages `DropIndex` for every selected droppable index (origin "c"/"k", never
   "pk", not already staged); hover says how many. Test: Ctrl-click two droppable indexes,
   "− Index" → two DropIndex changes.
2. Inline pending state: staged `CreateIndex` rows appended after real rows, name prefixed
   "+ ", green `Color32::from_rgb(90,170,90)`, Origin "Pending"; real indexes with a staged
   drop render struck-through in the error color; an edit pair renders the real row amber
   `Color32::from_rgb(210,150,50)` with Origin "Modified", no extra row.
3. Right-click a pending/modified/dropped row → "Revert change" unstages it (both halves of
   an edit). Test: revert a pending create row.
4. Replace the big staged panel in this view with a shared one-line bar
   `pending_changes_bar(&mut self, ui)`: "N pending changes" + plain "View changes" button
   → `View::Changes`; shown only when the table has staged structure changes. Toolbar count
   pluralises ("1 index", "2 indexes").

## Task 3: Structure view — inline pending columns, revert, compact bar
Files: src/app.rs (`structure`, `column_inspector`, `column_preview`).
1. Columns with staged RenameColumn/AlterColumn render amber; name cell "old → new" for
   renames; type/nullability/default cells show staged values. Staged AddColumn rows
   appended green, prefixed "+ ".
2. Right-click a pending/modified row → "Revert change" unstages it. Test: revert a rename.
3. Use `pending_changes_bar` (from Task 2) instead of the big panel.
4. Add a "+ Column" toolbar button (opens the existing Add column dialog) if not present,
   and a "− Column" that stages a new `Change::DropColumn { table, column }`
   (multi-select like Task 2). Implement `DropColumn` in `src/db.rs` (`Change`, `table()`),
   MySQL (`DROP COLUMN` clause in `table_clauses`), PostgreSQL
   (`ALTER TABLE … DROP COLUMN …;` in `src/db/postgres/changes/structure.rs`) and
   SQLite (reject with "Dropping columns is not supported for SQLite yet" unless the
   existing rebuild path supports it), plus `describe_change` ("Remove column X").
   Tests: MySQL clause unit test; describe_change.

## Task 4: Create, rename and drop tables
Files: src/db.rs, src/db/mysql/structure.rs, src/db/postgres/changes/structure.rs,
src/db/sqlite*.rs, src/app.rs, src/table_export.rs (sidebar actions).
1. New `Change::CreateTable { table, columns: Vec<ColumnDefinition>, primary_key:
   Vec<String> }` and `Change::RenameTable { table, to }`. MySQL: `CREATE TABLE … (…,
   PRIMARY KEY (…)) ENGINE=InnoDB` and `RENAME TABLE a TO b` (a CreateTable plan does not
   SHOW CREATE a non-existent table). PostgreSQL: `CREATE TABLE`, `ALTER TABLE … RENAME
   TO`. SQLite: `CREATE TABLE`, `ALTER TABLE … RENAME TO`. Unit tests for the generated
   SQL per engine where a pure function exists.
2. "New table…" dialog (`schema_dialog`): table name, a column grid (name, type, NOT NULL,
   default, PK checkbox) with add/remove rows, and a live read-only DDL preview of what will
   be staged (client-side text is fine; the reviewed plan is authoritative). Stages
   CreateTable. Entry points: sidebar context menu on empty space / table rows ("New
   table…") and a "+" next to the sidebar Tables heading.
3. Sidebar table context menu gets "Rename table…" (stages RenameTable via dialog). Keep
   existing Truncate/Drop actions. describe_change for both new variants.
4. Staged CreateTable/RenameTable are visible in the Changes tab (use the target table name
   as `table()` for CreateTable; the old name for RenameTable) and after apply the catalog
   refreshes (existing Applied handling).

## Task 5: Foreign keys and Modify Table dialog
Files: src/db.rs, src/db/mysql/structure.rs, src/db/postgres/changes/structure.rs,
src/app.rs.
1. `Change::AddForeignKey { table, name, columns: Vec<String>, ref_table: String,
   ref_columns: Vec<String>, on_delete: String, on_update: String }` (actions one of
   "RESTRICT","CASCADE","SET NULL","NO ACTION") and `Change::DropForeignKey { table, name }`.
   MySQL clauses `ADD CONSTRAINT … FOREIGN KEY (…) REFERENCES … (…) ON DELETE … ON UPDATE …`
   / `DROP FOREIGN KEY …`; PostgreSQL equivalents; SQLite: reject with a clear message.
   Unit tests for clauses and action validation.
2. "Modify table…" dialog (sidebar context menu and a Structure-view toolbar button):
   tabs Columns | Indexes | Foreign keys, each listing current + staged items with add /
   remove / edit actions reusing the existing drafts (AlterDraft, IndexDraft, ColumnDraft)
   or new FK draft; bottom: live SQL preview using `Pending::PlanPreview` (Task 1) with a
   "Refresh preview" button; footer Cancel + primary "Stage changes". Larger than other
   schema dialogs: width 760, still centered.
3. Foreign keys shown in a read-only "Keys" section of the Index view or the dialog's tab
   using the existing `foreign_keys` loaded with table data.

## Task 6: Database explorer tree
Files: src/app.rs (`sidebar` ~3419 and its table context menu ~3593), new module
src/explorer.rs if the tree logic is self-contained.
1. The sidebar table list becomes an expandable tree: database → Tables / Views →
   table → Columns (name : type, PK marker), Indexes, Foreign keys, Triggers. Column data
   comes from the loaded catalog (`objects[*].columns`); indexes/FKs/triggers load lazily
   via the existing table-details request when a table node is expanded, cached per table
   until schema refresh. Keep ranked search working (matching tables stay visible).
2. Context menus: on a table — Open data, Modify table…, New table…, Rename table…,
   Copy name, Generate ▸ (SELECT * … LIMIT 100 / INSERT template / DDL) opening the SQL in
   a new query tab, Truncate…, Drop…; on a column — Copy name; on an index — Drop index
   (stages), Edit index….
3. Keyboard: Up/Down move, Right/Left expand/collapse, Enter opens data. Bounded
   rendering for large catalogs (virtualized or row-limited).

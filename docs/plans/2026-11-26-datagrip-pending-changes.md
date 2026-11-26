# DataGrip-style pending structure changes

Spec: the user's request of 2026-11-26 (no separate spec file), with a screenshot of
the Index view where the staged-changes panel filled the whole view:
- The staging UI must not take over the view: the staged panel's footer stretched to
  the full height and hid the index list ("the staging environment").
- "Why can't I delete 2 indexes at the same time": allow selecting several indexes and
  dropping them in one action.
- "Provide a different tab to see changes, not directly opening them, and one can view
  it": a separate Changes tab to view staged changes (and the SQL that would run).
- "Something like JetBrains DataGrip": pending changes are shown inline where they
  apply (added = green, dropped = red strikethrough, modified = amber), each can be
  reverted, and nothing runs until the user submits from a review.

## Global constraints (bind every task)
- Follow `AGENTS.md` and `docs/UI-STYLE-GUIDE.md`: reuse `crate::controls::primary_button`
  (primary action) and `crate::controls::BUTTON_HEIGHT`; bounded rendering; no perpetual
  repaint; no database/network calls on the UI thread; no new dependencies.
- Nothing is executed without the user confirming the reviewed SQL. Previewing SQL must
  never apply anything and must never open the apply confirmation by itself.
- Structure changes are reviewed/applied on their own (MySQL commits DDL immediately):
  keep `staged_structure_panel`'s rule that apply is disabled while other tables' or
  row edits are staged.
- An index edit is staged as `DropIndex` immediately followed by `CreateIndex` on the same
  table and must always be shown and reverted as one change (existing grouping in
  `staged_structure_panel`, src/app.rs).
- TDD: write the failing test first and watch it fail. UI tests in
  `app::review_recovery_tests` (src/app.rs) must reuse the existing helpers `panel_app`
  (waits for the startup command), `panel_frame` (fixed 60 fps time steps) and
  `click_text`, so clicks are deterministic under a parallel `cargo test --lib`.
- Build/test commands (Git Bash): `export PATH="$HOME/.cargo/bin:$PATH"`, then
  `cargo test --lib <filter>`; the whole suite `cargo test --lib` must stay green
  (currently 934 passed, 265 ignored).
- Commit messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Task 1: Changes tab with SQL preview; fix the stretched panel layout
Files: src/app.rs (View enum ~line 363, `table_view_switch` ~8154, `Pending` ~370,
`Payload::Planned` handling ~1509, `staged_structure_panel`, `schema_dialog_footer`,
workspace view dispatch ~4136-4183, inspector ~3687-3702).
1. Add `View::Changes`. Add `(View::Changes, "Changes", 72.0)` as the last segment of
   `table_view_switch`. Opening it must not fetch table details or data.
2. Render the Changes view with the existing staged list (grouping, per-row Remove,
   Discard all, Review & apply…). Rows describe every structure change for the current
   table; below them, if the current table has staged row edits (InsertRow/DeleteRow/Cell),
   one weak line: "N row edits staged · review them from the Data view".
   Empty state: "No staged changes for this table."
3. Fix the layout bug: any right-to-left footer in a top-down Ui must be allocated with a
   fixed height (`ui.allocate_ui_with_layout(egui::vec2(ui.available_width(),
   crate::controls::BUTTON_HEIGHT), egui::Layout::right_to_left(egui::Align::Center), …)`),
   in both `staged_structure_panel` and `schema_dialog_footer`. Test: in a 1200×800 frame
   with 2 staged changes, the "Review & apply…" text's top is less than 200px below the
   "2 staged structure changes" header.
4. SQL preview: a "Preview SQL" button (plain) in the Changes view dispatches
   `Command::Plan(<current table's structure changes>)` with a new `Pending::PlanPreview`.
   When `Payload::Planned` arrives for `PlanPreview`, store
   `changes_preview: Option<(Vec<Change>, Vec<String>)>` — the exact changes previewed and
   the readable SQL (same `crate::review_sql::readable_dialect` mapping as `review_sql`) —
   and do NOT set `self.review` or call `submit_changes`. Show the SQL in a bounded,
   selectable monospace scroll area with a copy button, only while the stored changes
   equal the current ones; otherwise show "Preview SQL" again. Plan errors show inline.
   Tests: a preview reply leaves `review` None and fills `changes_preview`; changing the
   staged list hides the stale preview.
5. Inspector (right pane) in the Changes view: a short note
   ("Pending changes run only after you review and apply them."), no other content.

## Task 2: Index view — multi-select drop, inline pending rows, revert, compact bar
Files: src/app.rs (`index_view`, `selected_index` usages, index inspector).
1. Selection: plain click selects one index; Ctrl/Cmd-click toggles; Shift-click selects a
   range. Keep `selected_index` as the anchor/last-clicked (inspector), add a set of
   selected indexes. "− Index" stages `DropIndex` for every selected droppable index
   (origin "c" or "k", never "pk", not already staged); hover text says how many.
   Test: Ctrl-clicking two droppable indexes then "− Index" stages two DropIndex changes.
2. Inline pending state (DataGrip-like): staged `CreateIndex` for this table appear as extra
   rows after the real ones, name prefixed "+ ", text green (`Color32::from_rgb(90,170,90)`),
   Origin "Pending"; real indexes with a staged `DropIndex` render struck-through in the
   error color; an index edit (Drop+Create pair) renders the real row amber
   (`Color32::from_rgb(210,150,50)`) with Origin "Modified" and no extra row.
3. Revert: right-click any pending/modified/dropped row → context menu "Revert change",
   which unstages that change (both halves for an edit pair). Test: revert of a pending
   create row removes it from `changes`.
4. Replace the large staged panel in the Index view with a one-line bar shown only when
   the table has staged structure changes: "N pending changes" + plain button
   "View changes" that switches to `View::Changes`. Toolbar count text pluralises
   correctly ("1 index", "2 indexes").

## Task 3: Structure view — inline pending columns, revert, compact bar
Files: src/app.rs (`structure`, `column_inspector`, `column_preview`).
1. Columns with a staged RenameColumn/AlterColumn render amber; the name cell shows
   "old → new" for renames; type/nullability/default cells show the staged values.
   Staged AddColumn changes appear as extra green rows prefixed "+ ".
2. Right-click a pending/modified column row → "Revert change" unstages its changes.
   Test: revert on a renamed column removes the RenameColumn.
3. Same compact "N pending changes · View changes" bar as the Index view, replacing the
   large panel.

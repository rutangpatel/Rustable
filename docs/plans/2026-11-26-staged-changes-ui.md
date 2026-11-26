# Staged structure changes UI, centered schema dialogs, button emphasis

Spec: the user's request of 2026-11-26 (no separate spec file):
- Staged structure changes must be visible and interactive: see what is staged,
  remove individual items, discard all, and review/apply from the UI.
- Schema dialogs (Create/Edit index, Edit column, Add column, Rename column) are
  too small and not centered: make them larger and centered in the window.
- Button emphasis: the safe choice in a destructive confirmation is the blue
  primary button (e.g. Cancel), the destructive choice is grey (e.g. Discard).
  The main action of a form dialog is primary.

Global constraints: follow docs/UI-STYLE-GUIDE.md — reuse
`controls::primary_button` (selection fill + its foreground) and
`controls::BUTTON_HEIGHT`; no perpetual repaint; no new dependencies.

## Task 1: Safe choice is primary in discard/delete confirmations
- Write failing test in `session_windows.rs`: rendering `discard_confirmation`
  paints a rect filled with `selection.bg_fill` behind "Cancel" and not behind "Discard".
- Change `discard_confirmation` (shared by quit/close-window/close-tab/navigation)
  and the connection Delete confirmation (`connections.rs`) so Cancel uses
  `controls::primary_button`; Discard/Delete stay default (grey).
- Test: `cargo test --lib session_windows` → Expected: all pass.

## Task 2: Larger, centered schema dialogs
- Write failing test in `app.rs`: with an `IndexDraft` open on a 1920×1080 screen,
  the "Create index" title is horizontally centered (±40px) and the dialog is at
  least 520px wide.
- Add `schema_dialog(title, id)` returning an `egui::Window` anchored
  CENTER_CENTER, fixed width 560, not collapsible/resizable. Use it for Create/Edit
  index, Edit column properties, Add column, Rename column. Each gets a footer with
  Cancel (default) and the stage action as `primary_button`, right-aligned.
- Test: `cargo test --lib schema_dialog` → Expected: pass.

## Task 3: Staged structure changes panel
- Write failing tests: `describe_change` gives readable one-line text for
  CreateIndex/DropIndex/AlterColumn/AddColumn/RenameColumn; clicking a row's remove
  control in the panel removes exactly that change.
- Add `staged_structure_panel(ui)` shown in Structure and Index views when the
  current table has staged structure changes: one row per change with a remove (×)
  button, footer with "Discard all" (default) and "Review & apply…" (primary →
  `save_changes(false)`, which opens the existing SQL review).
- Test: `cargo test --lib staged_structure` → Expected: pass.

## Task 4: Verify, ship locally
- Full `cargo test --lib`, release build, install beside the running copy,
  update the graphify graph, commit, merge into `main`.

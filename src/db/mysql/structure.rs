//! MySQL/MariaDB structure changes. DDL commits implicitly, so each table's
//! staged changes become one ALTER TABLE: the server applies it atomically.
//! Column edits restate the server's own definition text token for token and
//! replace only the edited parts, so attributes the editor does not model
//! (AUTO_INCREMENT, COMMENT, ON UPDATE, character set) are kept exactly.
use super::*;
use sqlparser::tokenizer::{Token, Tokenizer, Whitespace};

/// Words that end a column's data type and start one of its attributes.
const ATTRIBUTES: &[&str] = &[
    "NOT", "NULL", "DEFAULT", "AUTO_INCREMENT", "COMMENT", "CHARACTER", "CHARSET", "COLLATE",
    "ON", "GENERATED", "AS", "VIRTUAL", "STORED", "PERSISTENT", "INVISIBLE", "VISIBLE",
    "UNIQUE", "PRIMARY", "KEY", "CHECK", "REFERENCES", "COLUMN_FORMAT", "STORAGE", "SRID",
    "ENGINE_ATTRIBUTE", "SECONDARY_ENGINE_ATTRIBUTE", "WITHOUT", "WITH", "COMPRESSED", "SERIAL",
];

fn keyword(token: &Token) -> Option<String> {
    match token {
        Token::Word(word) if word.quote_style.is_none() => Some(word.value.to_ascii_uppercase()),
        _ => None,
    }
}
fn is_attribute(token: &Token) -> bool {
    keyword(token).is_some_and(|word| ATTRIBUTES.contains(&word.as_str()))
}
fn is_space(token: &Token) -> bool {
    matches!(token, Token::Whitespace(Whitespace::Space | Whitespace::Newline | Whitespace::Tab))
}
fn text(tokens: &[Token]) -> String {
    tokens.iter().map(ToString::to_string).collect::<String>().trim().to_owned()
}
fn tokens(sql: &str, mode: Mode) -> Result<Vec<Token>, String> {
    // Without unescaping, every token prints back exactly as the server wrote it.
    Tokenizer::new(&crate::sql::mysql::Lexer(mode), sql).with_unescape(false).tokenize()
        .map_err(|error| format!("Cannot read the table definition: {error}"))
}

fn identifier(name: &str, what: &str) -> Result<String, String> {
    if name.is_empty() || name.chars().count() > 64 || name.contains('\0') || name.ends_with(' ') {
        return Err(format!("{what} names must have 1–64 characters, no NUL and no trailing space"));
    }
    Ok(quote(name))
}

/// Accepts a data type only (e.g. `VARCHAR(120)`, `INT UNSIGNED`, `ENUM('a','b')`).
fn data_type(input: &str, mode: Mode) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() || input.len() > 512 { return Err("Enter a data type".into()); }
    let mut depth = 0usize;
    let parsed = tokens(input, mode)?;
    if !matches!(parsed.first(), Some(Token::Word(word)) if word.quote_style.is_none()) {
        return Err("A data type starts with its name, e.g. VARCHAR(120)".into());
    }
    for token in &parsed {
        match token {
            Token::LParen => depth += 1,
            Token::RParen => depth = depth.checked_sub(1).ok_or("Unbalanced parentheses in data type")?,
            Token::Word(word) if word.quote_style.is_none() => {
                if depth == 0 && is_attribute(token) {
                    return Err(format!("Enter only the data type. Set NULL and defaults with the other fields, not `{}`.", word.value));
                }
            }
            Token::Number(..) | Token::Comma | Token::SingleQuotedString(_) => {}
            token if is_space(token) => {}
            _ => return Err("Enter only a data type, e.g. VARCHAR(120) or DECIMAL(10,2)".into()),
        }
    }
    if depth != 0 { return Err("Unbalanced parentheses in data type".into()); }
    Ok(input.to_owned())
}
fn is_text_type(sql: &str) -> bool {
    let first = sql.split(|c: char| c == '(' || c.is_whitespace()).next().unwrap_or("").to_ascii_lowercase();
    matches!(first.as_str(), "char" | "varchar" | "tinytext" | "text" | "mediumtext" | "longtext"
        | "enum" | "set" | "national" | "nchar" | "nvarchar")
}
fn literal(value: &Value, mode: Mode) -> Result<String, String> {
    Ok(::mysql::Value::try_from(value)?.as_sql(mode.no_backslash_escapes))
}

/// One column attribute. Text is the server's own spelling, printed back verbatim.
#[derive(Clone, Debug, PartialEq)]
enum Clause {
    Null { not_null: bool },
    Default(String),
    Charset(String),
    Other(String),
}
impl Clause {
    /// Clauses that must directly follow the data type.
    fn binds_to_type(&self) -> bool { matches!(self, Clause::Charset(_)) }
}
#[derive(Clone, Debug)]
struct ColumnSql {
    name: String,
    data_type: String,
    clauses: Vec<Clause>,
}
impl ColumnSql {
    fn generated(&self) -> bool {
        self.clauses.iter().any(|clause| matches!(clause, Clause::Other(text)
            if matches!(text.split_whitespace().next().unwrap_or("").to_ascii_uppercase().as_str(), "GENERATED" | "AS" | "VIRTUAL" | "STORED" | "PERSISTENT")))
    }
    fn sql(&self, name: &str) -> String {
        let mut parts = vec![quote(name), self.data_type.clone()];
        for clause in &self.clauses {
            parts.push(match clause {
                Clause::Null { not_null: true } => "NOT NULL".into(),
                Clause::Null { not_null: false } => "NULL".into(),
                Clause::Default(text) | Clause::Charset(text) | Clause::Other(text) => text.clone(),
            });
        }
        parts.join(" ")
    }
}

/// Splits one column definition from SHOW CREATE TABLE into its type and attributes.
fn column(segment: &[Token]) -> Result<ColumnSql, String> {
    let segment: Vec<&Token> = segment.iter().collect();
    let Some(Token::Word(name)) = segment.first() else { return Err("Unexpected column definition".into()) };
    let mut i = 1;
    let mut depth = 0usize;
    let type_start = i;
    while i < segment.len() && !(depth == 0 && is_attribute(segment[i])) {
        match segment[i] { Token::LParen => depth += 1, Token::RParen => depth = depth.saturating_sub(1), _ => {} }
        i += 1;
    }
    let slice = |from: usize, to: usize| text(&segment[from..to].iter().map(|t| (*t).clone()).collect::<Vec<_>>());
    let data_type = slice(type_start, i);
    let next_word = |from: usize| (from..segment.len()).find(|&j| !is_space(segment[j]));
    // Consumes a balanced (...) group starting at `start`; returns the index after it.
    let group_end = |start: usize| -> usize {
        let mut depth = 0usize;
        for (j, token) in segment.iter().enumerate().skip(start) {
            match token { Token::LParen => depth += 1, Token::RParen => { depth -= 1; if depth == 0 { return j + 1; } } _ => {} }
        }
        segment.len()
    };
    let mut clauses = Vec::new();
    while let Some(start) = next_word(i) {
        let word = keyword(segment[start]).unwrap_or_default();
        let end = match word.as_str() {
            "NOT" if next_word(start + 1).is_some_and(|j| keyword(segment[j]).as_deref() == Some("NULL")) => {
                clauses.push(Clause::Null { not_null: true });
                i = next_word(start + 1).unwrap() + 1;
                continue;
            }
            "NULL" => { clauses.push(Clause::Null { not_null: false }); i = start + 1; continue; }
            "DEFAULT" => {
                let value = next_word(start + 1).ok_or("Incomplete DEFAULT clause")?;
                let mut end = match segment[value] {
                    Token::LParen => group_end(value),
                    Token::Minus | Token::Plus => next_word(value + 1).map_or(segment.len(), |j| j + 1),
                    _ => value + 1,
                };
                if matches!(segment[value], Token::Word(_)) && let Some(j) = next_word(end) && segment[j] == &Token::LParen {
                    end = group_end(j);
                }
                clauses.push(Clause::Default(slice(start, end)));
                i = end;
                continue;
            }
            "CHARACTER" | "CHARSET" | "COLLATE" => {
                let mut end = next_word(start + 1).map_or(segment.len(), |j| j + 1);
                if word == "CHARACTER" { end = next_word(end).map_or(segment.len(), |j| j + 1); }
                clauses.push(Clause::Charset(slice(start, end)));
                i = end;
                continue;
            }
            _ => {
                let mut j = start + 1;
                let mut depth = 0usize;
                while j < segment.len() && !(depth == 0 && is_attribute(segment[j])) {
                    match segment[j] { Token::LParen => depth += 1, Token::RParen => depth = depth.saturating_sub(1), _ => {} }
                    j += 1;
                }
                j
            }
        };
        clauses.push(Clause::Other(slice(start, end)));
        i = end;
    }
    Ok(ColumnSql { name: name.value.replace("``", "`"), data_type, clauses })
}

/// Column definitions of a SHOW CREATE TABLE statement, in table order.
fn columns(ddl: &str, mode: Mode) -> Result<Vec<ColumnSql>, String> {
    segments(ddl, mode)?.into_iter()
        // Keys and constraints start with a keyword; columns with a quoted name.
        .filter(|segment| matches!(segment.first(), Some(Token::Word(word)) if word.quote_style == Some('`')))
        .map(|segment| column(&segment))
        .collect()
}

/// The comma-separated top-level definitions inside the table's parentheses, leading spaces removed.
fn segments(ddl: &str, mode: Mode) -> Result<Vec<Vec<Token>>, String> {
    let parsed = tokens(ddl, mode)?;
    let start = parsed.iter().position(|t| *t == Token::LParen).ok_or("Incomplete table definition")?;
    let mut depth = 0usize;
    let mut segments: Vec<Vec<Token>> = vec![Vec::new()];
    for token in &parsed[start..] {
        match token {
            Token::LParen => { depth += 1; if depth == 1 { continue; } }
            Token::RParen => { depth -= 1; if depth == 0 { break; } }
            Token::Comma if depth == 1 => { segments.push(Vec::new()); continue; }
            _ => {}
        }
        segments.last_mut().unwrap().push(token.clone());
    }
    Ok(segments.into_iter().map(|segment| segment.into_iter().skip_while(is_space).collect()).collect())
}

fn alter_column(column: &mut ColumnSql, data_type_change: &Option<String>, not_null: &Option<bool>,
    default: &Option<Option<Value>>, mode: Mode) -> Result<(), String> {
    if column.generated() && (data_type_change.is_some() || default.is_some()) {
        return Err(format!("{} is a generated column. Change its expression with SQL.", column.name));
    }
    if let Some(input) = data_type_change {
        column.data_type = data_type(input, mode)?;
        // Character sets only apply to text types; INT CHARACTER SET … is an error.
        if !is_text_type(&column.data_type) { column.clauses.retain(|c| !matches!(c, Clause::Charset(_))); }
    }
    if let Some(not_null) = not_null {
        column.clauses.retain(|c| !matches!(c, Clause::Null { .. }));
        let position = column.clauses.iter().position(|c| !c.binds_to_type()).unwrap_or(column.clauses.len());
        column.clauses.insert(position, Clause::Null { not_null: *not_null });
    }
    if let Some(default) = default {
        column.clauses.retain(|c| !matches!(c, Clause::Default(_)));
        if let Some(value) = default {
            let position = column.clauses.iter().position(|c| !c.binds_to_type() && !matches!(c, Clause::Null { .. }))
                .unwrap_or(column.clauses.len());
            column.clauses.insert(position, Clause::Default(format!("DEFAULT {}", literal(value, mode)?)));
        }
    }
    // MariaDB writes DEFAULT NULL for nullable columns; it is invalid once NOT NULL.
    if column.clauses.contains(&Clause::Null { not_null: true }) {
        column.clauses.retain(|c| !matches!(c, Clause::Default(text)
            if text.split_whitespace().map(str::to_ascii_uppercase).collect::<Vec<_>>() == ["DEFAULT", "NULL"]));
    }
    Ok(())
}

/// Column names of the table's PRIMARY KEY, read with the same tokenizer as the column definitions.
fn primary_key_columns(ddl: &str, mode: Mode) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for segment in segments(ddl, mode)? {
        let mut words = segment.iter().filter(|t| !is_space(t));
        let unquoted = |t: Option<&Token>, expected: &str| matches!(t, Some(Token::Word(w)) if w.quote_style.is_none() && w.value.eq_ignore_ascii_case(expected));
        if !(unquoted(words.next(), "PRIMARY") && unquoted(words.next(), "KEY")) { continue; }
        let mut depth = 0usize;
        for token in segment.iter().skip_while(|t| **t != Token::LParen) {
            match token {
                Token::LParen => depth += 1,
                Token::RParen => { depth -= 1; if depth == 0 { break; } }
                // Prefix lengths are numbers, not quoted names.
                Token::Word(word) if word.quote_style == Some('`') => names.push(word.value.replace("``", "`")),
                _ => {}
            }
        }
    }
    Ok(names)
}

/// Builds `ALTER TABLE` clauses for one table from its current definition.
fn table_clauses(ddl: &str, changes: &[&Change], mode: Mode) -> Result<Vec<String>, String> {
    let mut current = columns(ddl, mode)?;
    let original: Vec<String> = current.iter().map(|c| c.name.clone()).collect();
    let mut renamed: Vec<(String, String)> = Vec::new();
    let mut touched: Vec<String> = Vec::new();
    let (mut drops, mut adds, mut indexes, mut keys) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut dropped: Vec<String> = Vec::new();
    for change in changes {
        match change {
            Change::RenameColumn { from, to, .. } => {
                identifier(to, "Column")?;
                if original.iter().chain(renamed.iter().map(|(_, to)| to)).any(|name| name.eq_ignore_ascii_case(to) && !name.eq_ignore_ascii_case(from)) {
                    return Err(format!("A column named {to} already exists"));
                }
                if !original.contains(from) { return Err(format!("Column {from} no longer exists. Refresh the table.")); }
                renamed.retain(|(old, _)| old != from);
                renamed.push((from.clone(), to.clone()));
                if !touched.contains(from) { touched.push(from.clone()); }
            }
            Change::AlterColumn { column, data_type: new_type, not_null, default, .. } => {
                let entry = current.iter_mut().find(|c| &c.name == column)
                    .ok_or_else(|| format!("Column {column} no longer exists. Refresh the table."))?;
                alter_column(entry, new_type, not_null, default, mode)?;
                if !touched.contains(column) { touched.push(column.clone()); }
            }
            Change::AddColumn { definition, .. } => {
                let name = identifier(&definition.name, "Column")?;
                if original.iter().any(|c| c.eq_ignore_ascii_case(&definition.name)) {
                    return Err(format!("A column named {} already exists", definition.name));
                }
                let mut sql = format!("ADD COLUMN {name} {}", data_type(&definition.data_type, mode)?);
                if definition.not_null { sql.push_str(" NOT NULL"); }
                if let Some(value) = &definition.default { sql.push_str(&format!(" DEFAULT {}", literal(value, mode)?)); }
                adds.push(sql);
            }
            Change::DropColumn { column, .. } => {
                if !original.contains(column) { return Err(format!("Column {column} no longer exists. Refresh the table.")); }
                if primary_key_columns(ddl, mode)?.contains(column) { return Err("Change the primary key with SQL.".into()); }
                dropped.push(column.clone());
                drops.push(format!("DROP COLUMN {}", identifier(column, "Column")?));
            }
            Change::DropIndex { name, .. } => {
                if name.eq_ignore_ascii_case("PRIMARY") { return Err("Change the primary key with SQL.".into()); }
                drops.push(format!("DROP INDEX {}", identifier(name, "Index")?));
            }
            Change::CreateIndex { name, columns, unique, .. } => {
                let name = identifier(name, "Index")?;
                if columns.is_empty() { return Err("Select at least one index column".into()); }
                let mut keys = Vec::new();
                for (column, descending) in columns {
                    if !original.contains(column) { return Err(format!("Index column {column} no longer exists. Refresh the table.")); }
                    if renamed.iter().any(|(old, _)| old == column) {
                        return Err(format!("Save the rename of {column} before indexing it."));
                    }
                    keys.push(format!("{} {}", quote(column), if *descending { "DESC" } else { "ASC" }));
                }
                indexes.push(format!("ADD {}INDEX {name} ({})", if *unique { "UNIQUE " } else { "" }, keys.join(", ")));
            }
            Change::DropForeignKey { name, .. } => drops.push(format!("DROP FOREIGN KEY {}", identifier(name, "Constraint")?)),
            Change::AddForeignKey { name, columns, ref_table, ref_columns, on_delete, on_update, .. } => {
                for column in columns {
                    if !original.contains(column) { return Err(format!("Foreign key column {column} no longer exists. Refresh the table.")); }
                    if renamed.iter().any(|(old, _)| old == column) { return Err(format!("Save the rename of {column} before using it in a foreign key.")); }
                }
                keys.push(foreign_key_clause(name, columns, ref_table, ref_columns, on_delete, on_update)?);
            }
            _ => return Err("Save data edits and structure changes separately.".into()),
        }
    }
    if let Some(name) = touched.iter().find(|name| dropped.contains(name)) {
        return Err(format!("Column {name} is dropped and also changed. Unstage one of the changes."));
    }
    // CHANGE restates the full definition, so a rename and an edit of the same
    // column combine into one clause on every supported server version.
    let mut clauses = drops;
    for name in &touched {
        let column = current.iter().find(|c| &c.name == name).ok_or("Column no longer exists")?;
        let target = renamed.iter().find(|(old, _)| old == name).map_or(name.as_str(), |(_, new)| new.as_str());
        clauses.push(format!("CHANGE COLUMN {} {}", quote(name), column.sql(target)));
    }
    clauses.extend(adds);
    clauses.extend(indexes);
    clauses.extend(keys);
    Ok(clauses)
}

/// `ADD CONSTRAINT … FOREIGN KEY …`; the referenced table lives in the same database.
fn foreign_key_clause(name: &str, columns: &[String], ref_table: &str, ref_columns: &[String], on_delete: &str, on_update: &str) -> Result<String, String> {
    let (on_delete, on_update) = crate::db::validate_foreign_key(columns, ref_columns, on_delete, on_update)?;
    let list = |names: &[String]| names.iter().map(|n| identifier(n, "Column")).collect::<Result<Vec<_>, _>>().map(|v| v.join(", "));
    Ok(format!("ADD CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({}) ON DELETE {on_delete} ON UPDATE {on_update}",
        identifier(name, "Constraint")?, list(columns)?, identifier(ref_table, "Table")?, list(ref_columns)?))
}

pub(super) fn is_structure_change(change: &Change) -> bool {
    change.is_table_change() || matches!(change, Change::CreateIndex { .. } | Change::DropIndex { .. } | Change::AlterColumn { .. }
        | Change::AddColumn { .. } | Change::RenameColumn { .. } | Change::DropColumn { .. }
        | Change::AddForeignKey { .. } | Change::DropForeignKey { .. })
}

/// `CREATE TABLE` for a new InnoDB table named `table` in `schema`.
fn create_table_sql(schema: &str, table: &str, columns: &[ColumnDefinition], primary_key: &[String], mode: Mode) -> Result<String, String> {
    let qualified = format!("{}.{}", quote(schema), identifier(table, "Table")?);
    crate::db::validate_table_changes(&[Change::CreateTable { table: table.into(), columns: columns.to_vec(), primary_key: primary_key.to_vec() }])?;
    let mut parts = Vec::new();
    for definition in columns {
        let mut sql = format!("{} {}", identifier(&definition.name, "Column")?, data_type(&definition.data_type, mode)?);
        if definition.not_null { sql.push_str(" NOT NULL"); }
        if let Some(value) = &definition.default { sql.push_str(&format!(" DEFAULT {}", literal(value, mode)?)); }
        parts.push(sql);
    }
    if !primary_key.is_empty() {
        parts.push(format!("PRIMARY KEY ({})", primary_key.iter().map(|name| quote(name)).collect::<Vec<_>>().join(", ")));
    }
    Ok(format!("CREATE TABLE {qualified} ({}) ENGINE=InnoDB", parts.join(", ")))
}

fn rename_table_sql(schema: &str, from: &str, to: &str) -> Result<String, String> {
    let to = identifier(to, "Table")?;
    Ok(format!("RENAME TABLE {}.{} TO {}.{to}", quote(schema), quote(from), quote(schema)))
}

pub(super) fn plan(driver: &mut MysqlDriver, changes: &[Change]) -> Result<ChangePlan, String> {
    driver.require_idle()?;
    if !changes.iter().all(is_structure_change) {
        return Err("Save data edits and structure changes separately: MySQL commits structure changes immediately.".into());
    }
    crate::db::validate_table_changes(changes)?;
    let schema = driver.schemas.selected.clone().ok_or("Choose a database first")?;
    if changes.iter().any(Change::is_table_change) { return table_plan(driver, changes, &schema); }
    let mut tables: Vec<&str> = Vec::new();
    for change in changes { if !tables.contains(&change.table()) { tables.push(change.table()); } }
    let mut plan = ChangePlan::default();
    for table in tables {
        let qualified = format!("{}.{}", quote(&schema), quote(table));
        let row: Option<::mysql::Row> = driver.with_connection(|conn| conn.query_first(format!("SHOW CREATE TABLE {qualified}")))?;
        let ddl: String = row.and_then(|row| row.get(1)).ok_or("Table no longer exists")?;
        if !ddl.starts_with("CREATE TABLE") { return Err("Only base tables can be changed here.".into()); }
        let staged: Vec<&Change> = changes.iter().filter(|c| c.table() == table).collect();
        let clauses = table_clauses(&ddl, &staged, driver.mode)?;
        plan.schemas.push((qualified.clone(), driver.edit_schema_snapshot(&schema, table)?));
        plan.statements.push(PlannedStatement { sql: format!("ALTER TABLE {qualified} {}", clauses.join(", ")),
            parameters: Vec::new(), expected_rows: None });
    }
    Ok(plan)
}

fn table_exists(driver: &mut MysqlDriver, schema: &str, table: &str) -> Result<bool, String> {
    let row: Option<u8> = driver.with_connection(|conn| conn.exec_first(
        "SELECT 1 FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?", (schema, table)))?;
    Ok(row.is_some())
}

/// Create/rename plans: one statement per table. A created table has no snapshot (the
/// empty one means "must not exist at apply"); a renamed table is pinned to its definition.
fn table_plan(driver: &mut MysqlDriver, changes: &[Change], schema: &str) -> Result<ChangePlan, String> {
    let mut plan = ChangePlan::default();
    for change in changes {
        let qualified = format!("{}.{}", quote(schema), quote(change.table()));
        let (sql, snapshot) = match change {
            Change::CreateTable { table, columns, primary_key } => {
                if table_exists(driver, schema, table)? { return Err(format!("A table named {table} already exists.")); }
                (create_table_sql(schema, table, columns, primary_key, driver.mode)?, String::new())
            }
            Change::RenameTable { table, to } => {
                if table_exists(driver, schema, to)? { return Err(format!("A table named {to} already exists.")); }
                (rename_table_sql(schema, table, to)?, driver.edit_schema_snapshot(schema, table)?)
            }
            _ => return Err("Create and rename tables separately from other changes.".into()),
        };
        plan.schemas.push((qualified, snapshot));
        plan.statements.push(PlannedStatement { sql, parameters: Vec::new(), expected_rows: None });
    }
    Ok(plan)
}

pub(super) fn is_structure_plan(plan: &ChangePlan) -> bool {
    !plan.statements.is_empty() && plan.statements.iter().all(|s| ["ALTER TABLE ", "CREATE TABLE ", "RENAME TABLE "].iter().any(|p| s.sql.starts_with(p)))
}

pub(super) fn apply(driver: &mut MysqlDriver, plan: &ChangePlan) -> Result<(), String> {
    driver.require_idle()?;
    if plan.schemas.len() != plan.statements.len() || !plan.preconditions.is_empty() {
        return Err("Invalid structure review. Review the changes again.".into());
    }
    // Strict mode makes the server reject type changes that would truncate data
    // instead of silently altering rows; ALTER TABLE cannot be rolled back.
    let sql_mode: Option<String> = driver.with_connection(|conn| conn.query_first("SELECT @@SESSION.sql_mode"))?;
    let sql_mode = sql_mode.unwrap_or_default().to_ascii_uppercase();
    if !sql_mode.contains("STRICT_TRANS_TABLES") && !sql_mode.contains("STRICT_ALL_TABLES") {
        return Err("Structure changes require strict SQL mode (STRICT_TRANS_TABLES) so the server rejects data loss. No changes were made.".into());
    }
    for ((key, expected), statement) in plan.schemas.iter().zip(&plan.statements) {
        let (schema, table) = editing::snapshot_table(key)?;
        if statement.sql.starts_with("CREATE TABLE ") {
            if !expected.is_empty() || table_exists(driver, &schema, &table)? {
                return Err("A table with that name already exists. Refresh and review again.".into());
            }
        } else if driver.edit_schema_snapshot(&schema, &table)? != *expected {
            return Err("Table definition changed since review. Refresh and review again.".into());
        }
        driver.with_connection(|conn| conn.query_drop(&statement.sql))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const DDL: &str = "CREATE TABLE `users` (\n  `id` int(11) NOT NULL AUTO_INCREMENT,\n  `name` varchar(80) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin DEFAULT NULL COMMENT 'it''s a \\\\ name',\n  `score` decimal(10,2) NOT NULL DEFAULT -1.50,\n  `seen` timestamp NOT NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(),\n  `total` int(11) GENERATED ALWAYS AS (`id` * 2) VIRTUAL,\n  PRIMARY KEY (`id`),\n  KEY `name_idx` (`name`)\n) ENGINE=InnoDB AUTO_INCREMENT=3 DEFAULT CHARSET=utf8mb4";
    fn alter(changes: &[Change]) -> Result<String, String> {
        table_clauses(DDL, &changes.iter().collect::<Vec<_>>(), Mode::default()).map(|c| c.join(", "))
    }
    fn column_change(column: &str, data_type: Option<&str>, not_null: Option<bool>, default: Option<Option<Value>>) -> Change {
        Change::AlterColumn { table: "users".into(), column: column.into(), data_type: data_type.map(Into::into), not_null, default }
    }

    #[test]
    fn foreign_keys_drop_first_and_add_last() {
        let add = Change::AddForeignKey { table: "users".into(), name: "fk_o".into(), columns: vec!["id".into()], ref_table: "orders".into(),
            ref_columns: vec!["user_id".into()], on_delete: "cascade".into(), on_update: "NO ACTION".into() };
        let drop = Change::DropForeignKey { table: "users".into(), name: "fk_old".into() };
        let index = Change::DropIndex { table: "users".into(), name: "name_idx".into() };
        assert_eq!(alter(&[add.clone(), drop, index]).unwrap(),
            "DROP FOREIGN KEY `fk_old`, DROP INDEX `name_idx`, ADD CONSTRAINT `fk_o` FOREIGN KEY (`id`) REFERENCES `orders` (`user_id`) ON DELETE CASCADE ON UPDATE NO ACTION");
        let bad = |f: &dyn Fn(&mut Change)| { let mut c = add.clone(); f(&mut c); alter(&[c]).is_err() };
        assert!(bad(&|c| if let Change::AddForeignKey { on_delete, .. } = c { *on_delete = "CASCADE; DROP TABLE x".into() }));
        assert!(bad(&|c| if let Change::AddForeignKey { ref_columns, .. } = c { ref_columns.push("b".into()) }));
        assert!(bad(&|c| if let Change::AddForeignKey { columns, .. } = c { *columns = vec!["missing".into()] }));
        assert!(bad(&|c| if let Change::AddForeignKey { columns, ref_columns, .. } = c { columns.clear(); ref_columns.clear() }));
    }

    #[test]
    fn reads_columns_without_keys() {
        let names: Vec<_> = columns(DDL, Mode::default()).unwrap().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["id", "name", "score", "seen", "total"]);
    }

    #[test]
    fn rename_restates_every_attribute_exactly() {
        let sql = alter(&[Change::RenameColumn { table: "users".into(), from: "name".into(), to: "full`name".into() }]).unwrap();
        assert_eq!(sql, "CHANGE COLUMN `name` `full``name` varchar(80) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin DEFAULT NULL COMMENT 'it''s a \\\\ name'");
        let sql = alter(&[Change::RenameColumn { table: "users".into(), from: "id".into(), to: "user_id".into() }]).unwrap();
        assert_eq!(sql, "CHANGE COLUMN `id` `user_id` int(11) NOT NULL AUTO_INCREMENT");
    }

    #[test]
    fn edits_replace_only_the_requested_parts() {
        // Type change to a number drops the character set; comment survives.
        let sql = alter(&[column_change("name", Some("INT UNSIGNED"), None, None)]).unwrap();
        assert_eq!(sql, "CHANGE COLUMN `name` `name` INT UNSIGNED DEFAULT NULL COMMENT 'it''s a \\\\ name'");
        // NOT NULL removes MariaDB's implicit DEFAULT NULL and keeps the collation.
        let sql = alter(&[column_change("name", None, Some(true), None)]).unwrap();
        assert_eq!(sql, "CHANGE COLUMN `name` `name` varchar(80) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL COMMENT 'it''s a \\\\ name'");
        let sql = alter(&[column_change("score", None, None, Some(Some(Value::Text("x'\\".into()))))]).unwrap();
        assert_eq!(sql, "CHANGE COLUMN `score` `score` decimal(10,2) NOT NULL DEFAULT 'x\\'\\\\'");
        let sql = alter(&[column_change("seen", None, Some(false), Some(None))]).unwrap();
        assert_eq!(sql, "CHANGE COLUMN `seen` `seen` timestamp NULL ON UPDATE current_timestamp()");
        // Rename and edit of one column combine into one CHANGE clause.
        let sql = alter(&[column_change("score", Some("decimal(12,2)"), None, None),
            Change::RenameColumn { table: "users".into(), from: "score".into(), to: "points".into() }]).unwrap();
        assert_eq!(sql, "CHANGE COLUMN `score` `points` decimal(12,2) NOT NULL DEFAULT -1.50");
    }

    #[test]
    fn edited_index_is_dropped_and_recreated_in_one_statement() {
        let sql = alter(&[
            Change::DropIndex { table: "users".into(), name: "name_idx".into() },
            Change::CreateIndex { table: "users".into(), name: "name_idx".into(), columns: vec![("name".into(), false), ("id".into(), true)], unique: true },
        ]).unwrap();
        assert_eq!(sql, "DROP INDEX `name_idx`, ADD UNIQUE INDEX `name_idx` (`name` ASC, `id` DESC)");
    }

    #[test]
    fn dropped_columns_come_with_the_drops_and_never_with_edits() {
        assert!(alter(&[Change::DropColumn { table: "users".into(), column: "missing".into() }]).is_err());
        let sql = alter(&[Change::AddColumn { table: "users".into(), definition: ColumnDefinition { name: "x".into(), data_type: "INT".into(), not_null: false, default: None } },
            Change::DropColumn { table: "users".into(), column: "score".into() }]).unwrap();
        assert_eq!(sql, "DROP COLUMN `score`, ADD COLUMN `x` INT");
        assert!(is_structure_change(&Change::DropColumn { table: "users".into(), column: "score".into() }));
        assert!(alter(&[Change::DropColumn { table: "users".into(), column: "score".into() }, Change::RenameColumn { table: "users".into(), from: "score".into(), to: "points".into() }]).is_err());
        assert!(alter(&[column_change("score", None, Some(false), None), Change::DropColumn { table: "users".into(), column: "score".into() }]).is_err());
    }

    #[test]
    fn primary_key_detection_survives_quotes_parens_and_comments() {
        let ddl = "CREATE TABLE `t` (\n  `a``b)` int(11) NOT NULL,\n  `c` int(11) NOT NULL COMMENT 'PRIMARY KEY (`c`) fake',\n  `d` varchar(20) NOT NULL,\n  PRIMARY KEY (`a``b)`,`d`(10))\n) ENGINE=InnoDB";
        let drop = |column: &str| table_clauses(ddl, &[&Change::DropColumn { table: "t".into(), column: column.into() }], Mode::default());
        assert_eq!(drop("a`b)").unwrap_err(), "Change the primary key with SQL.");
        assert_eq!(drop("d").unwrap_err(), "Change the primary key with SQL.");
        assert_eq!(drop("c").unwrap(), ["DROP COLUMN `c`"]);
    }

    #[test]
    fn primary_key_columns_cannot_be_dropped() {
        assert_eq!(alter(&[Change::DropColumn { table: "users".into(), column: "id".into() }]).unwrap_err(), "Change the primary key with SQL.");
        assert!(alter(&[Change::DropColumn { table: "users".into(), column: "name".into() }]).is_ok());
    }

    #[test]
    fn rejects_unsafe_or_unsupported_requests() {
        assert!(alter(&[column_change("name", Some("INT NOT NULL"), None, None)]).is_err());
        assert!(alter(&[column_change("name", Some("INT; DROP TABLE users"), None, None)]).is_err());
        assert!(alter(&[column_change("total", Some("bigint"), None, None)]).is_err());
        assert!(alter(&[Change::RenameColumn { table: "users".into(), from: "name".into(), to: "ID".into() }]).is_err());
        assert!(alter(&[Change::DropIndex { table: "users".into(), name: "PRIMARY".into() }]).is_err());
        assert!(alter(&[Change::CreateIndex { table: "users".into(), name: "x".into(), columns: vec![("missing".into(), false)], unique: false }]).is_err());
        assert!(alter(&[Change::DeleteRow { table: "users".into(), original: vec![] }]).is_err());
    }
    fn def(name: &str, data_type: &str, not_null: bool, default: Option<Value>) -> ColumnDefinition {
        ColumnDefinition { name: name.into(), data_type: data_type.into(), not_null, default }
    }

    #[test]
    fn create_table_restates_columns_and_primary_key() {
        let columns = [def("id", "INT", true, None), def("na`me", "VARCHAR(80)", true, Some(Value::Text("x'y".into()))), def("n", "DECIMAL(10,2)", false, Some(Value::Integer(3)))];
        let sql = create_table_sql("app", "t", &columns, &["id".into()], Mode::default()).unwrap();
        assert_eq!(sql, "CREATE TABLE `app`.`t` (`id` INT NOT NULL, `na``me` VARCHAR(80) NOT NULL DEFAULT 'x\\'y', `n` DECIMAL(10,2) DEFAULT 3, PRIMARY KEY (`id`)) ENGINE=InnoDB");
        let keyless = create_table_sql("app", "t", &columns[..1], &[], Mode::default()).unwrap();
        assert_eq!(keyless, "CREATE TABLE `app`.`t` (`id` INT NOT NULL) ENGINE=InnoDB");
    }

    #[test]
    fn create_table_rejects_unsafe_input() {
        let one = |name: &str, ty: &str| create_table_sql("a", "t", &[def(name, ty, false, None)], &[], Mode::default());
        assert!(one("x", "INT; DROP TABLE t").is_err());
        assert!(one("x", "INT NOT NULL").is_err());
        assert!(one("", "INT").is_err());
        assert!(create_table_sql("a", "t", &[], &[], Mode::default()).is_err());
        assert!(create_table_sql("a", "t", &[def("x", "INT", false, None)], &["y".into()], Mode::default()).is_err());
        let named = |table: &str| create_table_sql("a", table, &[def("x", "INT", false, None)], &[], Mode::default());
        assert!(named(&"x".repeat(65)).is_err() && named("t ").is_err() && named("").is_err());
        assert!(named("t").is_ok());
    }

    #[test]
    fn rename_table_is_one_qualified_statement() {
        assert_eq!(rename_table_sql("app", "old`t", "new t").unwrap(), "RENAME TABLE `app`.`old``t` TO `app`.`new t`");
        assert!(rename_table_sql("app", "a", "").is_err());
        assert!(rename_table_sql("app", "a", &"x".repeat(65)).is_err());
    }

    #[test]
    fn table_statements_are_structure_plans() {
        let create = Change::CreateTable { table: "t".into(), columns: vec![def("x", "INT", false, None)], primary_key: vec![] };
        let rename = Change::RenameTable { table: "t".into(), to: "u".into() };
        assert!(is_structure_change(&create) && is_structure_change(&rename));
        let plan = |sql: &str| ChangePlan { statements: vec![PlannedStatement { sql: sql.into(), parameters: vec![], expected_rows: None }], ..Default::default() };
        assert!(is_structure_plan(&plan("CREATE TABLE `a`.`t` (`x` INT) ENGINE=InnoDB")));
        assert!(is_structure_plan(&plan("RENAME TABLE `a`.`t` TO `a`.`u`")));
        assert!(!is_structure_plan(&plan("DROP TABLE `a`.`t`")));
        // Other changes on a table being created or renamed are refused before any SQL is built.
        let alter = column_change("name", None, Some(true), None);
        assert!(crate::db::validate_table_changes(&[create, alter]).is_err());
    }
}

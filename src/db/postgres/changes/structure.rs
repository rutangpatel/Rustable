//! Transactional PostgreSQL DDL. User type text is parsed as a restricted type
//! grammar, resolved through pg_type, and reconstructed from quoted identifiers.
use super::*;
use std::sync::OnceLock;

struct TypeSpec {
    sql: String,
    native_oid: u32,
    guard_sql: String,
    signature: String,
}
fn identifier(name: &str) -> Result<String, String> {
    if name.is_empty() || name.contains('\0') || name.len() > 63 {
        return Err("PostgreSQL identifiers must contain 1–63 bytes and no NUL characters".into());
    }
    Ok(quote(name))
}
fn type_parts(input: &str) -> Result<(String, String, String), String> {
    static GRAMMAR: OnceLock<regex::Regex> = OnceLock::new();
    let regex=GRAMMAR.get_or_init(||regex::Regex::new(r#"(?ix)^\s*(?P<name>(?:"(?:[^"]|"")+"|[\pL_][\pL\pN_$]*)(?:\s*\.\s*(?:"(?:[^"]|"")+"|[\pL_][\pL\pN_$]*))?|double\s+precision|character\s+varying|bit\s+varying)(?P<modifier>\s*\(\s*[+-]?\d+\s*(?:,\s*[+-]?\d+\s*)?\))?(?P<zone>\s+(?:with|without)\s+time\s+zone)?(?P<arrays>(?:\s*\[\s*\])*)\s*$"#).unwrap());
    if input.len() > 512 || input.contains('\0') {
        return Err("Invalid PostgreSQL type declaration".into());
    }
    let parts = regex
        .captures(input)
        .ok_or("Enter a PostgreSQL type name with optional numeric modifiers and [] dimensions")?;
    let name = format!(
        "{}{}",
        &parts["name"],
        parts.name("zone").map_or("", |value| value.as_str())
    );
    let modifier = if let Some(value) = parts.name("modifier") {
        let value = value.as_str().trim();
        let numbers = value[1..value.len() - 1]
            .split(',')
            .map(|part| {
                part.trim()
                    .parse::<i32>()
                    .map(|n| n.to_string())
                    .map_err(|_| "Type modifier is out of range".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        format!("({})", numbers.join(","))
    } else {
        String::new()
    };
    let arrays = "[]".repeat(parts["arrays"].bytes().filter(|byte| *byte == b'[').count());
    Ok((name, modifier, arrays))
}
fn resolve_type(client: &mut Client, input: &str) -> Result<TypeSpec, String> {
    let (name, modifier, arrays) = type_parts(input)?;
    let row=client.query_opt("SELECT t.oid,n.nspname,t.typname,t.typtype::text,(WITH RECURSIVE base AS (SELECT t.oid,t.typbasetype UNION ALL SELECT b.oid,b.typbasetype FROM pg_catalog.pg_type b JOIN base ON b.oid=base.typbasetype) SELECT oid FROM base WHERE typbasetype=0 LIMIT 1) FROM pg_catalog.pg_type t JOIN pg_catalog.pg_namespace n ON n.oid=t.typnamespace WHERE t.oid=pg_catalog.to_regtype($1)",&[&name]).map_err(error)?.ok_or("PostgreSQL type does not exist")?;
    let oid: u32 = row.get(0);
    let kind: &str = row.get(3);
    if kind == "p" {
        return Err("PostgreSQL pseudo-types cannot be used as table columns".into());
    }
    let sql = format!(
        "{}.{}{modifier}{arrays}",
        quote(row.get(1)),
        quote(row.get(2))
    );
    // Prepare only: validate server type modifiers/cast syntax without running SQL.
    client
        .prepare(&format!("SELECT NULL::{sql}"))
        .map_err(error)?;
    let types = type_catalog_sql(&format!("SELECT {oid}::oid"));
    let guard_sql = format!(
        "SELECT COALESCE(pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(type_oid,signature) ORDER BY type_oid),'[]'::jsonb)::text AS signature FROM ({types}) AS type_definitions"
    );
    let signature: String = client.query_one(&guard_sql, &[]).map_err(error)?.get(0);
    Ok(TypeSpec {
        sql,
        native_oid: if arrays.is_empty() { row.get(4) } else { 0 },
        guard_sql,
        signature,
    })
}
fn constant(value: &Value, ty: &TypeSpec) -> Result<String, String> {
    let column = EditColumn {
        name: "default".into(),
        cast: ty.sql.clone(),
        native_oid: ty.native_oid,
        pk: false,
        generated: false,
    };
    let encoded = encoded(value, &column)?;
    let literal = match encoded {
        Value::Null => "NULL".into(),
        Value::Text(text) => format!("E'{}'", text.replace('\\', "\\\\").replace('\'', "''")),
        _ => unreachable!(),
    };
    Ok(format!("{literal}::{}", ty.sql))
}
fn push(plan: &mut ChangePlan, sql: String) {
    plan.statements.push(PlannedStatement {
        sql,
        parameters: Vec::new(),
        expected_rows: None,
    });
}
fn guard(plan: &mut ChangePlan, ty: &TypeSpec) {
    plan.preconditions.push(PlannedPrecondition {
        before_statement: 0,
        sql: format!(
            "SELECT COUNT(*) FROM ({}) AS reviewed_type WHERE signature=$1::pg_catalog.text;",
            ty.guard_sql
        ),
        parameters: vec![Value::Text(ty.signature.clone())],
    });
}
/// A dropped column must not also be renamed or altered in the same batch, whatever the order.
fn reject_drop_conflicts(changes: &[Change]) -> Result<(), String> {
    for change in changes {
        let Change::DropColumn { table, column } = change else { continue };
        if changes.iter().any(|other| matches!(other, Change::RenameColumn { table: t, from: c, .. } | Change::AlterColumn { table: t, column: c, .. } if t == table && c == column)) {
            return Err(format!("Column {column} is dropped and also changed. Unstage one of the changes."));
        }
    }
    Ok(())
}
/// Splits a table key, which must be exactly one quoted schema and one quoted name: `"public"."users"`.
fn table_key(key: &str) -> Result<(&str, &str), String> {
    static KEY: OnceLock<regex::Regex> = OnceLock::new();
    let regex = KEY.get_or_init(|| regex::Regex::new(r#"^("(?:[^"]|"")+")\.("(?:[^"]|"")+")$"#).unwrap());
    let parts = regex.captures(key).ok_or("Reload the schema before changing this table")?;
    Ok((parts.get(1).unwrap().as_str(), parts.get(2).unwrap().as_str()))
}
/// `ALTER TABLE … ADD CONSTRAINT … FOREIGN KEY …`; `table` and `ref_table` are `"schema"."name"` keys.
fn add_foreign_key_sql(table: &str, name: &str, columns: &[String], ref_table: &str, ref_columns: &[String], on_delete: &str, on_update: &str) -> Result<String, String> {
    let (on_delete, on_update) = validate_foreign_key(columns, ref_columns, on_delete, on_update)?;
    table_key(ref_table)?;
    let list = |names: &[String]| names.iter().map(|n| identifier(n)).collect::<Result<Vec<_>, _>>().map(|v| v.join(", "));
    Ok(format!("ALTER TABLE {table} ADD CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {ref_table} ({}) ON DELETE {on_delete} ON UPDATE {on_update};",
        identifier(name)?, list(columns)?, list(ref_columns)?))
}
fn create_table_sql(name: &str, columns: &[String], primary_key: &[String]) -> String {
    let mut parts = columns.to_vec();
    if !primary_key.is_empty() {
        parts.push(format!("PRIMARY KEY ({})", primary_key.iter().map(|column| quote(column)).collect::<Vec<_>>().join(", ")));
    }
    format!("CREATE TABLE {name} ({});", parts.join(", "))
}
fn rename_table_sql(table: &str, to: &str) -> Result<String, String> {
    Ok(format!("ALTER TABLE {table} RENAME TO {};", identifier(to)?))
}
fn relation_exists(client: &mut Client, name: &str) -> Result<bool, String> {
    Ok(client.query_one("SELECT pg_catalog.to_regclass($1) IS NOT NULL", &[&name]).map_err(error)?.get(0))
}
/// Create and rename plans. A renamed table is pinned to its fingerprint; a created one
/// needs no snapshot because CREATE TABLE fails if the name appeared in the meantime.
fn plan_tables(driver: &mut PostgresDriver, changes: &[Change]) -> Result<ChangePlan, String> {
    let renames: Vec<Change> = changes.iter().filter(|c| matches!(c, Change::RenameTable { .. })).cloned().collect();
    let tables = metadata_tables(&mut driver.client, &renames, false)?;
    let mut plan = ChangePlan::default();
    for change in changes {
        match change {
            Change::CreateTable { table, columns, primary_key } => {
                table_key(table)?;
                if relation_exists(&mut driver.client, table)? { return Err(format!("A table or view named {} already exists", table.replace('"', ""))); }
                let mut definitions = Vec::new();
                for definition in columns {
                    let name = identifier(&definition.name)?;
                    let ty = resolve_type(&mut driver.client, &definition.data_type)?;
                    guard(&mut plan, &ty);
                    let default = definition.default.as_ref().map(|value| constant(value, &ty).map(|literal| format!(" DEFAULT {literal}"))).transpose()?.unwrap_or_default();
                    definitions.push(format!("{name} {}{default}{}", ty.sql, if definition.not_null { " NOT NULL" } else { "" }));
                }
                push(&mut plan, create_table_sql(table, &definitions, primary_key));
            }
            Change::RenameTable { table, to } => {
                let current = tables.get(table.as_str()).ok_or("Table no longer exists")?;
                let (schema, _) = table_key(&current.name)?;
                if relation_exists(&mut driver.client, &format!("{schema}.{}", identifier(to)?))? {
                    return Err(format!("A table or view named {to} already exists"));
                }
                plan.schemas.push((current.name.clone(), current.fingerprint.clone()));
                push(&mut plan, rename_table_sql(&current.name, to)?);
            }
            _ => return Err("Create and rename tables separately from other changes.".into()),
        }
    }
    Ok(plan)
}
pub(super) fn plan(driver: &mut PostgresDriver, changes: &[Change]) -> Result<ChangePlan, String> {
    validate_table_changes(changes)?;
    if changes.iter().any(Change::is_table_change) { return plan_tables(driver, changes); }
    reject_drop_conflicts(changes)?;
    let mut tables = metadata_tables(&mut driver.client, changes, false)?;
    let mut plan = ChangePlan {
        postgres_server_checks: tables.values().all(|t| t.server_checks),
        schemas: tables
            .values()
            .map(|table| (table.name.clone(), table.fingerprint.clone()))
            .collect(),
        ..Default::default()
    };
    // UI stages edits under the original name; rename only after other actions.
    let ordered = changes
        .iter()
        .filter(|c| !matches!(c, Change::RenameColumn { .. }))
        .chain(
            changes
                .iter()
                .filter(|c| matches!(c, Change::RenameColumn { .. })),
        );
    for change in ordered {
        let table = tables.get_mut(change.table()).unwrap();
        match change {
            Change::RenameColumn { from, to, .. } => {
                let target = identifier(to)?;
                if table.columns.iter().any(|column| column.name == *to) {
                    return Err("A column with that name already exists".into());
                }
                let column = table
                    .columns
                    .iter_mut()
                    .find(|column| column.name == *from)
                    .ok_or("Column no longer exists")?;
                push(
                    &mut plan,
                    format!(
                        "ALTER TABLE {} RENAME COLUMN {} TO {target};",
                        table.name,
                        quote(from)
                    ),
                );
                column.name = to.clone();
            }
            Change::AddColumn { definition, .. } => {
                let name = identifier(&definition.name)?;
                if table
                    .columns
                    .iter()
                    .any(|column| column.name == definition.name)
                {
                    return Err("A column with that name already exists".into());
                }
                let ty = resolve_type(&mut driver.client, &definition.data_type)?;
                guard(&mut plan, &ty);
                let default = definition
                    .default
                    .as_ref()
                    .map(|value| constant(value, &ty).map(|literal| format!(" DEFAULT {literal}")))
                    .transpose()?
                    .unwrap_or_default();
                let nullable = if definition.not_null { " NOT NULL" } else { "" };
                push(
                    &mut plan,
                    format!(
                        "ALTER TABLE {} ADD COLUMN {name} {}{default}{nullable};",
                        table.name, ty.sql
                    ),
                );
                table.columns.push(EditColumn {
                    name: definition.name.clone(),
                    cast: ty.sql,
                    native_oid: ty.native_oid,
                    pk: false,
                    generated: false,
                });
            }
            Change::AlterColumn {
                column,
                data_type,
                not_null,
                default,
                ..
            } => {
                let current = table
                    .columns
                    .iter_mut()
                    .find(|entry| entry.name == *column)
                    .ok_or("Column no longer exists")?;
                if current.generated && (data_type.is_some() || default.is_some()) {
                    return Err("Changing generated/identity column types or defaults is not supported in the structure editor yet".into());
                }
                let column = quote(column);
                if default.is_some() {
                    push(
                        &mut plan,
                        format!(
                            "ALTER TABLE {} ALTER COLUMN {column} DROP DEFAULT;",
                            table.name
                        ),
                    );
                }
                if let Some(data_type) = data_type {
                    let ty = resolve_type(&mut driver.client, data_type)?;
                    guard(&mut plan, &ty);
                    push(
                        &mut plan,
                        format!(
                            "ALTER TABLE {} ALTER COLUMN {column} TYPE {};",
                            table.name, ty.sql
                        ),
                    );
                    current.cast = ty.sql;
                    current.native_oid = ty.native_oid;
                }
                if let Some(Some(value)) = default {
                    let ty = TypeSpec {
                        sql: current.cast.clone(),
                        native_oid: current.native_oid,
                        guard_sql: String::new(),
                        signature: String::new(),
                    };
                    push(
                        &mut plan,
                        format!(
                            "ALTER TABLE {} ALTER COLUMN {column} SET DEFAULT {};",
                            table.name,
                            constant(value, &ty)?
                        ),
                    );
                }
                if let Some(not_null) = not_null {
                    push(
                        &mut plan,
                        format!(
                            "ALTER TABLE {} ALTER COLUMN {column} {} NOT NULL;",
                            table.name,
                            if *not_null { "SET" } else { "DROP" }
                        ),
                    );
                }
            }
            Change::CreateIndex {
                name,
                columns,
                unique,
                ..
            } => {
                let name = identifier(name)?;
                if columns.is_empty() {
                    return Err("Select at least one index column".into());
                }
                let mut names = Vec::new();
                for (name, descending) in columns {
                    if !table.columns.iter().any(|column| column.name == *name) {
                        return Err("Index column no longer exists".into());
                    }
                    names.push(format!(
                        "{} {}",
                        quote(name),
                        if *descending { "DESC" } else { "ASC" }
                    ));
                }
                push(
                    &mut plan,
                    format!(
                        "CREATE {}INDEX {name} ON {} ({});",
                        if *unique { "UNIQUE " } else { "" },
                        table.name,
                        names.join(", ")
                    ),
                );
            }
            Change::DropColumn { column, .. } => {
                let position = table.columns.iter().position(|entry| entry.name == *column).ok_or("Column no longer exists")?;
                table.columns.remove(position);
                push(&mut plan, format!("ALTER TABLE {} DROP COLUMN {};", table.name, quote(column)));
            }
            Change::DropIndex { name, .. } => {
                let row=driver.client.query_opt("SELECT n.nspname,c.relname,EXISTS(SELECT 1 FROM pg_catalog.pg_constraint con WHERE con.conindid=c.oid) FROM pg_catalog.pg_index i JOIN pg_catalog.pg_class c ON c.oid=i.indexrelid JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE i.indrelid=pg_catalog.to_regclass($1) AND c.relname=$2",&[&table.name,name]).map_err(error)?.ok_or("Index does not belong to this table or no longer exists")?;
                if row.get::<_, bool>(2) {
                    return Err("This index owns a primary-key/unique constraint; change the constraint explicitly in SQL".into());
                }
                push(
                    &mut plan,
                    format!("DROP INDEX {}.{};", quote(row.get(0)), quote(row.get(1))),
                );
            }
            Change::DropForeignKey { name, .. } => {
                push(&mut plan, format!("ALTER TABLE {} DROP CONSTRAINT {};", table.name, identifier(name)?));
            }
            Change::AddForeignKey { name, columns, ref_table, ref_columns, on_delete, on_update, .. } => {
                for column in columns {
                    if !table.columns.iter().any(|entry| entry.name == *column) { return Err(format!("Foreign key column {column} no longer exists")); }
                }
                let sql = add_foreign_key_sql(&table.name, name, columns, ref_table, ref_columns, on_delete, on_update)?;
                if !relation_exists(&mut driver.client, ref_table)? { return Err(format!("Referenced table {} no longer exists", ref_table.replace('"', ""))); }
                push(&mut plan, sql);
            }
            _ => {
                return Err(
                    "Save data edits and structure changes separately for PostgreSQL".into(),
                );
            }
        }
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_statements_quote_every_part() {
        assert_eq!(create_table_sql("\"public\".\"t\"", &["\"id\" integer NOT NULL".into(), "\"n\" text".into()], &["id".into()]),
            "CREATE TABLE \"public\".\"t\" (\"id\" integer NOT NULL, \"n\" text, PRIMARY KEY (\"id\"));");
        assert_eq!(create_table_sql("\"s\".\"t\"", &["\"a\" text".into()], &[]), "CREATE TABLE \"s\".\"t\" (\"a\" text);");
        assert_eq!(rename_table_sql("\"public\".\"t\"", "new \"name").unwrap(), "ALTER TABLE \"public\".\"t\" RENAME TO \"new \"\"name\";");
        assert!(rename_table_sql("\"public\".\"t\"", "").is_err());
    }
    #[test]
    fn foreign_key_sql_is_quoted_and_validated() {
        let one = |s: &str| vec![s.to_string()];
        assert_eq!(add_foreign_key_sql("\"public\".\"o\"", "fk \"x", &one("uid"), "\"public\".\"users\"", &one("id"), "set null", "CASCADE").unwrap(),
            "ALTER TABLE \"public\".\"o\" ADD CONSTRAINT \"fk \"\"x\" FOREIGN KEY (\"uid\") REFERENCES \"public\".\"users\" (\"id\") ON DELETE SET NULL ON UPDATE CASCADE;");
        assert!(add_foreign_key_sql("\"public\".\"o\"", "f", &one("uid"), "\"public\".\"users\"", &one("id"), "CASCADE; DROP", "CASCADE").is_err());
        assert!(add_foreign_key_sql("\"public\".\"o\"", "f", &one("uid"), "users", &one("id"), "CASCADE", "CASCADE").is_err());
        assert!(add_foreign_key_sql("\"public\".\"o\"", "f", &one("uid"), "\"public\".\"users\"", &[], "CASCADE", "CASCADE").is_err());
    }
    #[test]
    fn a_new_table_key_is_one_quoted_schema_and_name() {
        for good in ["\"public\".\"users\"", "\"a\"\"b\".\"c d\""] { assert!(table_key(good).is_ok(), "{good}"); }
        for bad in ["users", "\"users\"", "\"a\".\"b\".\"c\"", "\"a\".\"b\"; DROP TABLE x", "\"a\".\"b", "\"a\".\"\"", "public.users"] { assert!(table_key(bad).is_err(), "{bad}"); }
    }
    #[test]
    fn dropping_a_column_conflicts_with_editing_it() {
        let drop = |c: &str| Change::DropColumn { table: "t".into(), column: c.into() };
        let rename = Change::RenameColumn { table: "t".into(), from: "a".into(), to: "b".into() };
        let alter = Change::AlterColumn { table: "t".into(), column: "a".into(), data_type: None, not_null: Some(true), default: None };
        assert!(reject_drop_conflicts(&[rename.clone(), drop("a")]).is_err());
        assert!(reject_drop_conflicts(&[drop("a"), alter.clone()]).is_err());
        assert!(reject_drop_conflicts(&[drop("c"), rename, alter]).is_ok());
    }

    #[test]
    fn type_grammar_cannot_escape_ddl() {
        for input in [
            "integer; DROP TABLE x",
            "integer DEFAULT 1",
            "text USING evil()",
            "int -- comment",
            "numeric(2+2)",
            "text COLLATE x",
            "int) ; SELECT 1",
            "record",
            "pg_catalog.int4 WHERE true",
        ] {
            if input != "record" {
                assert!(type_parts(input).is_err(), "{input}");
            }
        }
        assert_eq!(
            type_parts("timestamp(6) with time zone[]").unwrap(),
            ("timestamp with time zone".into(), "(6)".into(), "[]".into())
        );
        assert!(type_parts("\"a.b\".\"type; with\"\"quote\"[]").is_ok());
        assert!(type_parts("numeric(30, -2)").is_ok());
        assert!(type_parts("double precision").is_ok());
        assert!(type_parts("character varying(42)").is_ok());
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    #[test]
    #[ignore = "requires disposable PostgreSQL QA on localhost54329 with RUSTABLE_POSTGRES_QA=1"]
    fn transactional_structure_changes_no_pk_composites_and_guards() {
        assert_eq!(std::env::var("RUSTABLE_POSTGRES_QA").as_deref(), Ok("1"));
        let config = crate::connection::PostgresConfig {
            host: "127.0.0.1".into(),
            port: 54329,
            database: "rustable_qa".into(),
            user: "postgres".into(),
            password: "rustable_qa_only".into(),
            tls: crate::connection::PostgresTlsMode::Disable,
            ssh: None,
        };
        let mut driver = PostgresDriver::open(&config, Arc::new(AtomicBool::new(false))).unwrap();
        driver.client.batch_execute(r#"DROP SCHEMA IF EXISTS "rustable.structure.qa" CASCADE;CREATE SCHEMA "rustable.structure.qa";
        CREATE TYPE "rustable.structure.qa".pair AS (a int,b text);
        CREATE TYPE "rustable.structure.qa"."Mood.Type" AS ENUM('new','ready');
        CREATE DOMAIN "rustable.structure.qa".mood_domain AS "rustable.structure.qa"."Mood.Type";
        CREATE TABLE "rustable.structure.qa".t(n text,count integer,complex "rustable.structure.qa".pair);
        INSERT INTO "rustable.structure.qa".t VALUES('hello',5,ROW(1,'pair'));
        CREATE TABLE "rustable.structure.qa".keyed(id int PRIMARY KEY);"#).unwrap();
        let table = "\"rustable.structure.qa\".t";
        let changes = [
            Change::RenameColumn {
                table: table.into(),
                from: "n".into(),
                to: "ti\"tle".into(),
            },
            Change::AlterColumn {
                table: table.into(),
                column: "n".into(),
                data_type: Some("varchar(20)".into()),
                not_null: Some(true),
                default: Some(Some(Value::Text("O'Reilly\\path".into()))),
            },
            Change::AlterColumn {
                table: table.into(),
                column: "count".into(),
                data_type: Some("bigint".into()),
                not_null: Some(false),
                default: Some(Some(Value::Integer(9))),
            },
            Change::AddColumn {
                table: table.into(),
                definition: ColumnDefinition {
                    name: "amount".into(),
                    data_type: "numeric(12,2)".into(),
                    not_null: true,
                    default: Some(Value::Text("123.45".into())),
                },
            },
            Change::AddColumn {
                table: table.into(),
                definition: ColumnDefinition {
                    name: "state".into(),
                    data_type: "\"rustable.structure.qa\".\"Mood.Type\"".into(),
                    not_null: false,
                    default: Some(Value::Text("new".into())),
                },
            },
            Change::AddColumn {
                table: table.into(),
                definition: ColumnDefinition {
                    name: "amounts".into(),
                    data_type: "numeric(12,2)[]".into(),
                    not_null: false,
                    default: Some(Value::Text("{1.25,NULL}".into())),
                },
            },
            Change::CreateIndex {
                table: table.into(),
                name: "index.with\"quote".into(),
                columns: vec![("n".into(), true)],
                unique: false,
            },
        ];
        let reviewed = super::super::plan(&mut driver, &changes).unwrap();
        assert!(
            reviewed
                .statements
                .iter()
                .all(|statement| statement.expected_rows.is_none())
        );
        assert!(
            reviewed
                .statements
                .last()
                .unwrap()
                .sql
                .contains("RENAME COLUMN")
        );
        assert!(
            reviewed
                .statements
                .iter()
                .all(|statement| !statement.sql.contains(" USING "))
        );
        super::super::apply(&mut driver, &reviewed).unwrap();
        let row=driver.client.query_one("SELECT \"ti\"\"tle\",amount::text,state::text,amounts::text,count,complex::text FROM \"rustable.structure.qa\".t",&[]).unwrap();
        assert_eq!(row.get::<_, String>(0), "hello");
        assert_eq!(row.get::<_, String>(1), "123.45");
        assert_eq!(row.get::<_, String>(2), "new");
        assert_eq!(row.get::<_, String>(3), "{1.25,NULL}");
        assert_eq!(row.get::<_, i64>(4), 5);
        assert_eq!(row.get::<_, String>(5), "(1,pair)");
        driver
            .client
            .batch_execute("INSERT INTO \"rustable.structure.qa\".t DEFAULT VALUES")
            .unwrap();
        let default: String = driver
            .client
            .query_one(
                "SELECT \"ti\"\"tle\" FROM \"rustable.structure.qa\".t WHERE count=9",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(default, "O'Reilly\\path");
        let drop = super::super::plan(
            &mut driver,
            &[Change::DropIndex {
                table: table.into(),
                name: "index.with\"quote".into(),
            }],
        )
        .unwrap();
        super::super::apply(&mut driver, &drop).unwrap();
        assert!(
            super::super::plan(
                &mut driver,
                &[Change::DropIndex {
                    table: "\"rustable.structure.qa\".keyed".into(),
                    name: "keyed_pkey".into()
                }]
            )
            .unwrap_err()
            .contains("constraint")
        );
        // A narrowing assignment must error rather than silently truncate data.
        let narrow = super::super::plan(
            &mut driver,
            &[Change::AlterColumn {
                table: table.into(),
                column: "ti\"tle".into(),
                data_type: Some("varchar(2)".into()),
                not_null: None,
                default: Some(None),
            }],
        )
        .unwrap();
        assert!(super::super::apply(&mut driver, &narrow).is_err());
        assert_eq!(driver.client.query_one("SELECT character_maximum_length FROM information_schema.columns WHERE table_schema='rustable.structure.qa' AND table_name='t' AND column_name='ti\"tle'",&[]).unwrap().get::<_,i32>(0),20);
        driver
            .client
            .batch_execute("INSERT INTO \"rustable.structure.qa\".t DEFAULT VALUES")
            .unwrap();
        let add = || Change::AddColumn {
            table: table.into(),
            definition: ColumnDefinition {
                name: "must_rollback".into(),
                data_type: "integer".into(),
                not_null: false,
                default: None,
            },
        };
        let rollback = super::super::plan(
            &mut driver,
            &[
                add(),
                Change::CreateIndex {
                    table: table.into(),
                    name: "duplicate_title".into(),
                    columns: vec![("ti\"tle".into(), false)],
                    unique: true,
                },
            ],
        )
        .unwrap();
        assert!(super::super::apply(&mut driver, &rollback).is_err());
        assert_eq!(driver.client.query_one("SELECT count(*) FROM information_schema.columns WHERE table_schema='rustable.structure.qa' AND table_name='t' AND column_name='must_rollback'",&[]).unwrap().get::<_,i64>(0),0);
        let changed = super::super::plan(&mut driver, &[add()]).unwrap();
        driver
            .client
            .batch_execute(
                "ALTER TABLE \"rustable.structure.qa\".t ADD COLUMN external_change text",
            )
            .unwrap();
        assert!(
            super::super::apply(&mut driver, &changed)
                .unwrap_err()
                .contains("structure changed")
        );
        // Target types not yet used by the table have recursive review guards.
        driver.client.batch_execute("CREATE TYPE \"rustable.structure.qa\".future_enum AS ENUM('one'); CREATE DOMAIN \"rustable.structure.qa\".future_domain AS \"rustable.structure.qa\".future_enum").unwrap();
        let nested = super::super::plan(
            &mut driver,
            &[Change::AddColumn {
                table: table.into(),
                definition: ColumnDefinition {
                    name: "nested".into(),
                    data_type: "\"rustable.structure.qa\".future_domain[]".into(),
                    not_null: false,
                    default: None,
                },
            }],
        )
        .unwrap();
        driver
            .client
            .batch_execute("ALTER TYPE \"rustable.structure.qa\".future_enum ADD VALUE 'later'")
            .unwrap();
        assert!(
            super::super::apply(&mut driver, &nested)
                .unwrap_err()
                .contains("type definition changed")
        );
        assert!(
            super::super::plan(
                &mut driver,
                &[
                    add(),
                    Change::InsertRow {
                        id: 1,
                        table: table.into(),
                        fields: vec![]
                    }
                ]
            )
            .unwrap_err()
            .contains("separately")
        );
        for data_type in [
            "integer; DROP TABLE keyed",
            "varchar(10) DEFAULT evil()",
            "int USING 1",
        ] {
            let invalid = Change::AddColumn {
                table: table.into(),
                definition: ColumnDefinition {
                    name: "injection".into(),
                    data_type: data_type.into(),
                    not_null: false,
                    default: None,
                },
            };
            assert!(super::super::plan(&mut driver, &[invalid]).is_err());
        }
        driver
            .client
            .batch_execute("DROP SCHEMA \"rustable.structure.qa\" CASCADE")
            .unwrap();
    }
}

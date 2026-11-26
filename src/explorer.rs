//! Pure helpers for the sidebar database explorer: SQL generation and key navigation.
use crate::db::Object;

pub(crate) fn quote(engine: &str, value: &str) -> String {
    let delimiter = if matches!(engine, "MySQL" | "MariaDB") { '`' } else { '"' };
    format!("{delimiter}{}{delimiter}", value.replace(delimiter, &format!("{delimiter}{delimiter}")))
}

/// Fully qualified, quoted table name for the engine.
pub(crate) fn quoted_table(engine: &str, object: &Object) -> Result<String, String> {
    let stale = "Reload the schema before changing this table";
    match engine {
        "SQLite" => Ok(quote(engine, &object.name)),
        "PostgreSQL" => Ok(format!(
            "{}.{}",
            quote(engine, object.schema.as_deref().ok_or(stale)?),
            quote(engine, object.display_name.as_deref().ok_or(stale)?)
        )),
        "MySQL" | "MariaDB" => Ok(format!(
            "{}.{}",
            quote(engine, object.schema.as_deref().ok_or(stale)?),
            quote(engine, &object.name)
        )),
        _ => Err("Table actions are not supported by this database".into()),
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Generate { Select, Insert, Ddl }

pub(crate) fn generate(engine: &str, object: &Object, what: Generate) -> Result<String, String> {
    if let Generate::Ddl = what {
        return if object.ddl.trim().is_empty() { Err("No definition is loaded for this object".into()) } else { Ok(object.ddl.clone()) };
    }
    let table = quoted_table(engine, object)?;
    Ok(match what {
        Generate::Select => format!("SELECT * FROM {table} LIMIT 100;"),
        _ => {
            let columns: Vec<_> = object.columns.iter().filter(|c| !c.generated).map(|c| quote(engine, &c.name)).collect();
            if columns.is_empty() { return Err("No columns are loaded for this table".into()); }
            format!("INSERT INTO {table} ({})\nVALUES ({});", columns.join(", "), vec!["NULL"; columns.len()].join(", "))
        }
    })
}

/// Row key of a column node; table nodes use the object name.
pub(crate) fn column_key(table: &str, column: &str) -> String { format!("{table}\0{column}") }

pub(crate) fn step(keys: &[String], current: Option<&str>, delta: isize) -> Option<usize> {
    if keys.is_empty() { return None; }
    let at = current.and_then(|c| keys.iter().position(|k| k == c));
    Some(match at { Some(i) => (i as isize + delta).clamp(0, keys.len() as isize - 1) as usize, None => 0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Column;

    fn table() -> Object {
        let col = |name: &str, generated| Column { name: name.into(), data_type: "int".into(), not_null: false, default: String::new(), pk: false, generated };
        Object { schema: Some("public".into()), display_name: Some("us\"ers".into()), metadata_error: None,
            columns: vec![col("id", false), col("g", true), col("na\"me", false)], name: "public.users".into(), kind: "table".into(), ddl: "CREATE TABLE x ();".into() }
    }

    #[test]
    fn generated_sql_quotes_per_engine_and_skips_generated_columns() {
        let t = table();
        assert_eq!(generate("PostgreSQL", &t, Generate::Select).unwrap(), "SELECT * FROM \"public\".\"us\"\"ers\" LIMIT 100;");
        assert_eq!(generate("MySQL", &t, Generate::Insert).unwrap(),
            "INSERT INTO `public`.`public.users` (`id`, `na\"me`)\nVALUES (NULL, NULL);");
        assert_eq!(generate("PostgreSQL", &t, Generate::Ddl).unwrap(), "CREATE TABLE x ();");
    }

    #[test]
    fn step_clamps_and_starts_at_first_row() {
        let keys: Vec<String> = ["a", "b"].map(String::from).to_vec();
        assert_eq!(step(&keys, None, 1), Some(0));
        assert_eq!(step(&keys, Some("a"), 1), Some(1));
        assert_eq!(step(&keys, Some("b"), 1), Some(1));
        assert_eq!(step(&keys, Some("a"), -1), Some(0));
    }
}

use super::{Context, Fetch, Kind, Schema, TableName, changes_schema};

fn at(marked: &str, kind: Option<Kind>) -> Option<Context> {
    let (before, after) = marked.split_once('|').expect("caret marker");
    Context::at(&format!("{before}{after}"), before.chars().count(), kind)
}

fn inserts(text: &str, kind: Option<Kind>, schema: &Schema) -> Vec<String> {
    at(text, kind)
        .expect("completion context")
        .items(schema)
        .into_iter()
        .map(|item| item.insert)
        .collect()
}

#[test]
fn syntax_uses_the_dialect_and_works_without_a_connection() {
    let schema = Schema::default();
    assert_eq!(inserts("sel|ect", None, &schema), ["SELECT"]);
    assert_eq!(
        inserts(
            "SELECT * FROM accounts WHERE name il|",
            Some(Kind::Postgres),
            &schema
        ),
        ["ILIKE"]
    );
    assert_eq!(
        inserts(
            "SELECT * FROM accounts WHERE name il|",
            Some(Kind::Mysql),
            &schema
        ),
        Vec::<String>::new()
    );
    assert_eq!(inserts("sho|", Some(Kind::Mysql), &schema), ["SHOW TABLES"]);
    assert_eq!(inserts("pra|", Some(Kind::Sqlite), &schema), ["PRAGMA"]);
}

#[test]
fn ignores_comments_and_strings_including_dialect_specific_quoting() {
    for (sql, kind) in [
        ("SELECT '-- FRO|M'", Kind::Sqlite),
        ("SELECT 1; -- FRO|M", Kind::Mysql),
        ("SELECT 1; # FRO|M", Kind::Mysql),
        ("SELECT $s$; FRO|M$s$", Kind::Postgres),
        ("SELECT E'a\\' FRO|M'", Kind::Postgres),
        ("SELECT /* nest /* comment */ FRO|M */ 1", Kind::Postgres),
    ] {
        assert!(at(sql, Some(kind)).is_none(), "{sql}");
    }
}

#[test]
fn tables_and_aliased_columns_use_the_catalog_and_replace_only_the_identifier() {
    let cities = TableName {
        schema: Some("travel".into()),
        name: "Cities".into(),
    };
    let places = TableName {
        schema: Some("travel".into()),
        name: "places".into(),
    };
    let kind = Some(Kind::Postgres);
    let mut schema = Schema::default();
    let request = at(
        "SELECT c.żó|ź FROM travel.\"Cities\" AS c JOIN travel.places p ON true",
        kind,
    )
    .unwrap();
    assert_eq!(request.fetch(&schema), Some(Fetch::Tables));
    schema.tables = Some(vec![cities.clone(), places.clone()]);
    assert_eq!(request.fetch(&schema), Some(Fetch::Columns(cities.clone())));
    schema
        .columns
        .insert(cities, vec!["żółć".into(), "Name".into()]);
    schema.columns.insert(places, vec!["żółwie".into()]);
    assert_eq!(request.fetch(&schema), None);
    let items = request.items(&schema);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].replace, 9..12);
    assert_eq!(items[0].insert, "\"żółć\"");
    assert_eq!(
        inserts("SELECT * FROM Ci|", kind, &schema),
        ["\"travel\".\"Cities\""]
    );
    assert_eq!(
        inserts("SELECT * FROM travel.\"Ci|ties\"", kind, &schema),
        ["\"Cities\""]
    );
}

#[test]
fn table_references_follow_the_current_select_and_comma_list() {
    let kind = Some(Kind::Sqlite);
    let tables = ["first", "second", "outer_table"].map(|name| TableName {
        schema: None,
        name: name.into(),
    });
    let schema = Schema {
        tables: Some(tables.to_vec()),
        columns: tables
            .into_iter()
            .map(|table| {
                let column = format!("{}-id", table.name);
                (table, vec![column])
            })
            .collect(),
    };
    assert_eq!(
        inserts("SELECT b.sec| FROM first a, second b", kind, &schema),
        ["\"second-id\""]
    );
    assert_eq!(
        inserts(
            "SELECT * FROM outer_table WHERE id IN (SELECT b.sec| FROM second b)",
            kind,
            &schema
        ),
        ["\"second-id\""]
    );
    assert_eq!(
        inserts(
            "SELECT b.sec| FROM second b; SELECT * FROM first",
            kind,
            &schema
        ),
        ["\"second-id\""]
    );
}

#[test]
fn matches_folded_names_and_insert_columns() {
    let table = TableName {
        schema: None,
        name: "accounts".into(),
    };
    let schema = Schema {
        tables: Some(vec![table.clone()]),
        columns: [(table, vec!["email".into()])].into(),
    };
    assert_eq!(
        inserts(
            "SELECT A.ema| FROM ACCOUNTS a",
            Some(Kind::Postgres),
            &schema
        ),
        ["\"email\""]
    );
    assert_eq!(
        inserts("SELECT A.ema| FROM ACCOUNTS a", Some(Kind::Sqlite), &schema),
        ["\"email\""]
    );
    assert_eq!(
        inserts(
            "INSERT INTO accounts (ema|) VALUES ('x')",
            Some(Kind::Sqlite),
            &schema
        ),
        ["\"email\""]
    );
}

#[test]
fn notices_ddl_in_sql_scripts() {
    assert!(changes_schema(
        "-- change\nSELECT 1; ALTER TABLE cities ADD zip int",
        Kind::Sqlite
    ));
    assert!(!changes_schema(
        "SELECT '; DROP TABLE cities'",
        Kind::Sqlite
    ));
}

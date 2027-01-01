use super::read::{Column, Index};
use super::*;
use crate::database::grid::Was;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

fn column(name: &str, kind: &str, key: bool) -> Column {
    Column {
        name: name.into(),
        kind: kind.into(),
        key,
        nullable: !key,
        ..Column::default()
    }
}

fn texts(values: &[Option<&str>]) -> super::super::Row {
    values
        .iter()
        .map(|value| value.map(str::to_owned))
        .collect()
}

/// Two rows of a table of `MySQL`, as they were read.
fn page() -> Page {
    let source = Source {
        name: "Shop".into(),
        kind: Kind::Mysql,
        ..Source::default()
    };
    let table = TableName {
        schema: None,
        name: "orders".into(),
    };
    let mut page = Page::new(&source, "Local", &table);
    page.take_structure(Structure {
        schema: Some("qa".into()),
        engine: Some("InnoDB".into()),
        columns: vec![
            column("id", "bigint(20)", true),
            column("total", "decimal(10,2)", false),
            column("note", "text", false),
            column("photo", "blob", false),
        ],
        ..Structure::default()
    });
    page.take_rows(rows());
    page
}

fn rows() -> Rows {
    let columns = ["id", "total", "note", "photo"];
    Rows {
        table: Table {
            columns: columns.map(str::to_owned).to_vec(),
            rows: vec![
                texts(&[Some("1"), Some("5.00"), None, None]),
                texts(&[Some("2"), Some("7.50"), Some("it's"), None]),
            ],
        },
        ..Rows::default()
    }
}

#[test]
fn cells_wait_on_the_page_and_follow_their_row() {
    let mut page = page();
    assert!(page.editable());
    page.put(1, 1, Some("8".into()));
    page.put(0, 2, Some(String::new()));
    assert_eq!(page.changes.len(), 1, "leaving an empty field is no change");
    assert_eq!(page.was(&page.table(), 1, 1), Some(Was(Some("7.50"))));
    assert!(page.change(&page.table(), 0, 0).is_none(), "the key stays");
    assert!(page.change(&page.table(), 0, 3).is_none(), "not a text");
    // The same rows in another order.
    let mut other = rows();
    other.table.rows.reverse();
    page.take_rows(other);
    assert_eq!(page.table().rows[0][1].as_deref(), Some("8"));
    assert_eq!(
        page.statements(),
        "UPDATE `orders` SET `total` = 8\nWHERE `id` = 2 AND `total` = 7.50;"
    );
    // The value of before is no change any more.
    page.put(0, 1, Some("7.50".into()));
    assert!(page.changes.is_empty());
    page.put(0, 2, None);
    assert!(page.statements().ends_with("AND `note` = 'it\'\'s';"));
    page.typing = Some(grid::Typing {
        row: 1,
        column: 1,
        text: "6".into(),
        fresh: false,
    });
    page.take_rows(rows());
    let typed = page.table().rows[0][1].clone();
    assert_eq!(
        typed.as_deref(),
        Some("6"),
        "a cell that was open when other rows came"
    );
    page.discard();
    assert_eq!(page.table().rows, rows().table.rows);
}

#[test]
fn a_conflict_asks_which_value_stays() {
    let mut page = page();
    page.put(0, 1, Some("6".into()));
    let conflict = MysqlReply::Conflict {
        cell: 0,
        current: Some("9.00".into()),
    };
    assert!(page.receive(Done::Cells(Ok(conflict))).is_none());
    assert!(matches!(page.dialog, Some(Dialog::Conflict(0, Some(_)))));
    assert_eq!(page.changes.len(), 1);
    let saved = page.receive(Done::Cells(Ok(MysqlReply::Results(Vec::new()))));
    assert!(matches!(saved, Some(Action::Load)) && page.changes.is_empty());
}

#[test]
fn only_what_is_safe_can_be_changed() {
    let mut page = page();
    page.source.read_only = true;
    assert!(!page.editable());
    page.source.read_only = false;
    page.source.kind = Kind::Postgres;
    assert!(!page.editable());
    page.source.kind = Kind::Mysql;
    if let Some(structure) = &mut page.structure {
        structure.columns[0].key = false;
    }
    assert!(
        !page.editable(),
        "a row without a key cannot be found again"
    );
}

#[test]
fn an_index_is_made_again_in_one_statement() {
    let index = Index {
        name: "by_total".into(),
        columns: vec![("total".into(), true), ("id".into(), false)],
        ..Index::default()
    };
    let mut draft = change::IndexDraft::from(&index);
    draft.name = "totals".into();
    draft.unique = true;
    assert_eq!(
        draft.statement("`orders`").as_deref(),
        Some(
            "ALTER TABLE `orders` DROP INDEX `by_total`, \
             ADD UNIQUE INDEX `totals` USING BTREE (`total` DESC, `id` ASC)"
        )
    );
    draft.columns.push(("id".into(), true));
    assert_eq!(draft.statement("`orders`"), None);
}

#[test]
fn a_double_click_changes_a_cell_in_its_place() {
    let draw = |ui: &mut Ui, page: &mut Page| {
        crate::theme::apply(ui.ctx(), "material");
        page.rows_part(ui, None);
    };
    let mut harness = Harness::builder()
        .with_size(vec2(900.0, 400.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(draw, page());
    harness.run_steps(3);
    harness.get_by_label("7.50").click();
    harness.step();
    harness.get_by_label("7.50").click();
    harness.run_steps(3);
    assert!(harness.state().typing.is_some());
    harness.event(egui::Event::Text("8.25".into()));
    harness.run_steps(2);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    let page = harness.state();
    assert!(page.typing.is_none());
    assert_eq!(page.changes[0].value.as_deref(), Some("8.25"));
    harness.get_by_label("Save changes");
    harness.get_by_label("was: 7.50");
    // Escape leaves the cell as it was.
    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    harness.event(egui::Event::Text("1".into()));
    harness.run_steps(2);
    harness.key_press(egui::Key::Escape);
    harness.run_steps(3);
    assert_eq!(harness.state().changes[0].value.as_deref(), Some("8.25"));
}

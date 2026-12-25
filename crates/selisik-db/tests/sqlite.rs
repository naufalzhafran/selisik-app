#[macro_use]
mod common;

use common::{Report, Suite, insert, keys, row, update};
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_db::*;
use std::path::Path;

const SLOW: &str =
    "with recursive n(i) as (select 1 union all select i + 1 from n) select count(*) from n";

fn connection(path: &str) -> SavedConnection {
    let mut connection = SavedConnection::new(ConnectionKind::Sqlite);
    connection.database = Some(path.into());
    connection
}

async fn suite(connection: &SavedConnection) -> Suite {
    Suite {
        db: connect(connection, &Limits::default()).await.unwrap(),
        transactions: true,
        generated_columns: true,
        slow_query: SLOW,
    }
}

fn new_file(folder: &Path) -> SavedConnection {
    let mut connection = connection(folder.join("test.db").to_str().unwrap());
    connection.options = serde_json::json!({ "createDatabaseFile": true });
    connection
}

async fn run_all(suite: &Suite, name: &str) {
    let mut report = Report::default();
    suite.set_up().await;
    suite.run_common(&mut report).await;
    report.run("dotted_names", dotted_names(suite)).await;
    report.run("booleans", booleans(suite)).await;
    report.run("big_integers", big_integers(suite)).await;
    report.run("triggers", triggers(suite)).await;
    report.run("truncates_all", truncates_all(suite)).await;
    report.finish(name);
}

#[tokio::test(flavor = "multi_thread")]
async fn file() {
    let folder = tempfile::tempdir().unwrap();
    let connection = new_file(folder.path());
    let writable = suite(&connection).await;
    run_all(&writable, "SQLite file").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn memory() {
    run_all(&suite(&connection("")).await, "SQLite memory").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn read_only() {
    let folder = tempfile::tempdir().unwrap();
    let mut connection = new_file(folder.path());
    suite(&connection).await.set_up().await;
    connection.read_only = true;
    let mut report = Report::default();
    suite(&connection).await.run_read_only(&mut report).await;
    report.finish("SQLite read-only");
}

async fn dotted_names(suite: &Suite) {
    suite.sql("create table `foo.bar` (id integer, name varchar(255)); insert into `foo.bar` values (1, 'Dot')").await;
    let table = TableRef::from("foo.bar");
    assert!(suite.db.primary_keys(&table).await.unwrap().is_empty());
    let rows = suite.select("foo.bar", TableQuery::default()).await;
    assert_eq!(rows.get(0, "name"), Some(&"Dot".into()));
    assert!(
        suite
            .db
            .table_script(&table)
            .await
            .unwrap()
            .contains("foo.bar")
    );
}

async fn booleans(suite: &Suite) {
    suite.sql("create table withbooleans (id integer primary key, flag boolean); insert into withbooleans values (1, 1), (2, 0)").await;
    let table = "withbooleans";
    let changes = Changes {
        inserts: vec![insert(
            table,
            vec![row([("id", 3.into()), ("flag", true.into())])],
        )],
        updates: vec![
            update(table, keys([("id", 1)]), "flag", false.into()),
            update(table, keys([("id", 2)]), "flag", Value::Null),
        ],
        deletes: Vec::new(),
    };
    suite.db.apply_changes(&changes, None).await.unwrap();
    let rows = suite
        .rows("select flag from withbooleans order by id")
        .await;
    assert_eq!(rows.rows, [[Value::Int(0)], [Value::Null], [Value::Int(1)]]);
}

async fn big_integers(suite: &Suite) {
    suite.sql("create table big (a int, b bigint, c unsigned big int); insert into big values (326335020369620480, 326335020369620480, -9223372036854775808)").await;
    let rows = suite.select("big", TableQuery::default()).await;
    let big = Value::Int(326_335_020_369_620_480);
    assert_eq!(rows.rows, [[big.clone(), big, Value::Int(i64::MIN)]]);
}

async fn triggers(suite: &Suite) {
    let sql = "CREATE TRIGGER sqlmods AFTER UPDATE ON addresses FOR EACH ROW WHEN old.state IS NULL
        BEGIN UPDATE addresses SET state = 'NY' WHERE rowid = NEW.rowid; END";
    let results = suite.sql(&format!("{sql}; select 1")).await;
    assert_eq!(
        (results.len(), results[0].command.as_str()),
        (2, "CREATE_TRIGGER")
    );
    let triggers = suite.db.list_triggers(&"addresses".into()).await.unwrap();
    assert_eq!(
        (triggers[0].name.as_str(), triggers[0].sql.as_deref()),
        ("sqlmods", Some(sql))
    );
}

async fn truncates_all(suite: &Suite) {
    suite.db.truncate_all(None).await.unwrap();
    let rows = suite.rows("select count(*) as n from organizations").await;
    assert_eq!(rows.rows, [[Value::Int(0)]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_files() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("text.db");
    std::fs::write(
        &path,
        "some data to make it invalid sqlite file, longer than its header",
    )
    .unwrap();
    let open = async |path: &Path| {
        let connection = connection(path.to_str().unwrap());
        connect(&connection, &Limits::default())
            .await
            .map(drop)
            .unwrap_err()
            .to_string()
    };
    assert_eq!(open(&path).await, "file is not a database");
    let missing = folder.path().join("missing.db");
    assert!(open(&missing).await.starts_with("Database file not found"));
    assert!(!missing.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn double_quotes_are_names() {
    let suite = suite(&connection("")).await;
    let error = suite
        .db
        .query("select \"text\"", &QueryOptions::default())
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "no such column: \"text\" - should this be a string literal in single-quotes?"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn restores_a_backup() {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name).to_string_lossy().into_owned();
    std::fs::File::create(path("a.db")).unwrap();
    let suite = suite(&connection(&path("a.db"))).await;
    suite
        .sql("create table a (id int); insert into a values (1)")
        .await;
    let backup = path("it's a backup.db");
    let into = selisik_db::sql::Dialect::Sqlite.text(&backup);
    let sql = format!("VACUUM INTO {into}");
    suite.sql(&sql).await;
    suite
        .sql("insert into a values (2); create table b (id int)")
        .await;
    std::fs::write(
        path("text.db"),
        "not a database, but longer than its header",
    )
    .unwrap();
    let wrong = suite.db.restore_file(Path::new(&path("text.db"))).await;
    assert!(wrong.is_err());
    assert_eq!(suite.rows("select id from a").await.rows.len(), 2);
    suite.db.restore_file(Path::new(&backup)).await.unwrap();
    assert_eq!(suite.rows("select id from a").await.rows.len(), 1);
    assert_eq!(suite.tables().await.len(), 1);
}

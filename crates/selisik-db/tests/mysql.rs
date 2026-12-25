//! MySQL and MariaDB. Needs the servers of `tests/databases.sh`.

#[macro_use]
mod common;

use common::{Report, Suite, insert, keys, row, texts, update};
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_db::*;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Server {
    Mysql51 = 55551,
    Mysql57 = 55557,
    Mysql8 = 55508,
    Mariadb = 55510,
}

use Server::*;

fn connection(server: Server, database: &str) -> SavedConnection {
    let mut connection = SavedConnection::new(match server {
        Mariadb => ConnectionKind::Mariadb,
        _ => ConnectionKind::Mysql,
    });
    connection.host = Some("127.0.0.1".into());
    connection.port = Some(server as u16);
    connection.username = Some("root".into());
    connection.password = Some("test".into());
    connection.database = Some(database.into());
    connection
}

async fn open(connection: &SavedConnection) -> Suite {
    let db = connect(connection, &Limits::default()).await.unwrap();
    let old = db.version().starts_with("5.1.");
    Suite {
        generated_columns: !old,
        db,
        transactions: !old,
        slow_query: "select sleep(5)",
    }
}

/// Makes a new database, so that tests can run at the same time and again.
async fn create(server: Server, name: &str) -> SavedConnection {
    let suite = open(&connection(server, "test")).await;
    suite.sql(&format!("drop database if exists {name}")).await;
    suite
        .db
        .create_database(name, "utf8", "utf8_general_ci")
        .await
        .unwrap();
    connection(server, name)
}

async fn run_all(server: Server, name: &str) {
    let suite = open(&create(server, "banana").await).await;
    suite.set_up().await;
    let mut report = Report::default();
    suite.run_common(&mut report).await;
    let suite = Mysql(suite, server);
    cases!(
        report,
        suite,
        reads_names_with_dots,
        lists_routines,
        keeps_question_marks,
        inserts_bits,
        updates_bits,
        alters_unsigned_columns,
        inserts_values_as_bits,
        finds_binary_columns,
        reads_index_prefixes,
        reads_binary_collation,
        reorders_columns,
        alters_columns,
        renames_indexed_column,
        reads_enums,
        reads_foreign_key_actions,
        reads_views_and_triggers,
        decodes_values,
        reads_procedure_results,
        ignores_comment_at_the_end,
        explains_delimiter,
        undoes_script_in_transaction,
        stops_unread_stream,
        stops_dropped_query,
        limits_connections,
        truncates_all,
    );
    report.finish(name);
}

async fn run_read_only(server: Server, name: &str) {
    let mut connection = create(server, "read_only").await;
    open(&connection).await.set_up().await;
    connection.read_only = true;
    let mut report = Report::default();
    open(&connection).await.run_read_only(&mut report).await;
    report.finish(name);
}

macro_rules! servers {
    ($($test:ident, $read_only:ident, $server:ident;)*) => {
        $(
            #[tokio::test(flavor = "multi_thread")]
            #[ignore = "needs a server"]
            async fn $test() {
                run_all($server, stringify!($test)).await;
            }

            #[tokio::test(flavor = "multi_thread")]
            #[ignore = "needs a server"]
            async fn $read_only() {
                run_read_only($server, stringify!($read_only)).await;
            }
        )*
    };
}

servers! {
    mysql51, read_only51, Mysql51;
    mysql57, read_only57, Mysql57;
    mysql8, read_only8, Mysql8;
    mariadb, read_only_mariadb, Mariadb;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn socket() {
    let folder = tempfile::tempdir_in("/tmp").unwrap();
    let path = folder.path().join("mysqld.sock");
    common::socket(path.clone(), Mysql8 as u16);
    let mut connection = connection(Mysql8, "test");
    connection.host = Some("notarealhost".into());
    connection.use_socket = true;
    connection.socket_path = path.to_str().map(Into::into);
    let rows = open(&connection).await.rows("SELECT 1 AS a").await;
    assert_eq!(rows.get(0, "a"), Some(&Value::Int(1)));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn encrypts() {
    let mut connection = connection(Mysql8, "test");
    let cipher = async |suite: &Suite| {
        texts(&suite.rows("show status like 'Ssl_cipher'").await, "Value").remove(0)
    };
    assert_eq!(cipher(&open(&connection).await).await, "");
    connection.ssl = true;
    let suite = open(&connection).await;
    assert_ne!(cipher(&suite).await, "");

    let rows = suite
        .rows("select load_file('/var/lib/mysql/ca.pem') as pem")
        .await;
    let Some(Value::Bytes(pem)) = rows.get(0, "pem") else {
        panic!("{rows:?}");
    };
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("ca.pem");
    std::fs::write(&path, pem).unwrap();
    connection.ssl_ca_file = path.to_str().map(Into::into);
    open(&connection).await;

    // A certificate of someone else.
    std::fs::write(&path, include_str!("other-ca.pem")).unwrap();
    let error = connect(&connection, &Limits::default())
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("certificate"), "{error}");
    connection.ssl_reject_unauthorized = false;
    open(&connection).await;
    connection.ssl_ca_file = Some("/missing.pem".into());
    let error = connect(&connection, &Limits::default())
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("/missing.pem"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn reports_connection_errors() {
    let failed = async |connection: &SavedConnection| {
        connect(connection, &Limits::default())
            .await
            .err()
            .unwrap()
            .to_string()
    };
    let mut wrong = connection(Mysql8, "test");
    wrong.password = Some("wrong".into());
    let error = failed(&wrong).await;
    let expected = "Database Connection Error: Access denied for user 'root'@";
    assert!(error.starts_with(expected), "{error}");
    let missing = failed(&connection(Mysql8, "missing")).await;
    assert_eq!(
        missing,
        "Database Connection Error: Unknown database 'missing'"
    );
    let mut refused = connection(Mysql8, "test");
    refused.port = Some(1);
    let refused = failed(&refused).await;
    assert!(refused.contains("refused"), "{refused}");
}

struct Mysql(Suite, Server);

/// A table with columns to move or change.
struct Case {
    name: &'static str,
    columns: &'static str,
    /// The first server that has what the table needs.
    since: Server,
    /// Statements that only work if the columns kept what they had, and what
    /// the last one returns.
    check: Option<(&'static str, &'static [&'static str])>,
}

const fn case(
    name: &'static str,
    since: Server,
    columns: &'static str,
    check: Option<(&'static str, &'static [&'static str])>,
) -> Case {
    Case {
        name,
        columns,
        since,
        check,
    }
}

impl Mysql {
    async fn save(&self, changes: Changes) -> Vec<Rows> {
        self.0.db.apply_changes(&changes, None).await.unwrap()
    }

    async fn insert(&self, table: &str, rows: Vec<RowData>) -> Result<Vec<Rows>> {
        let changes = Changes {
            inserts: vec![insert(table, rows)],
            ..Changes::default()
        };
        self.0.db.apply_changes(&changes, None).await
    }

    async fn reads_names_with_dots(&self) {
        self.0
            .sql(
                "CREATE TABLE `foo.bar` (id integer, name varchar(255));
                INSERT INTO `foo.bar` (id, name) values (1, 'Dot McDot')",
            )
            .await;
        let table = TableRef::from("foo.bar");
        let db = &self.0.db;
        assert!(db.primary_keys(&table).await.unwrap().is_empty());
        let rows = self.0.select("foo.bar", TableQuery::default()).await;
        assert_eq!(texts(&rows, "name"), ["Dot McDot"]);
        assert!(db.table_script(&table).await.unwrap().contains("`foo.bar`"));
        assert!(db.outgoing_keys(&table).await.unwrap().is_empty());
        db.table_properties(&table).await.unwrap();
    }

    async fn lists_routines(&self) {
        let options = QueryOptions::default();
        for sql in [
            "CREATE FUNCTION isEligible(age INTEGER, bananas varchar(30)) RETURNS VARCHAR(20) DETERMINISTIC
            BEGIN IF age > 18 THEN RETURN ('yes'); ELSE RETURN ('No'); END IF; END",
            "CREATE PROCEDURE proc_userdetails(IN uid INT)
            BEGIN SELECT id, email FROM people WHERE id = uid; END",
            "CREATE PROCEDURE no_parameters() BEGIN SELECT 1 AS a; SELECT 2 AS b; END",
        ] {
            self.0.db.query(sql, &options).await.unwrap();
        }
        let routines = self
            .0
            .db
            .list_routines(&NameFilter::default())
            .await
            .unwrap();
        let found = routines.iter().map(|routine| {
            let params = routine.params.as_ref().map(|params| {
                let param = |param: &RoutineParam| (param.name.clone(), param.data_type.clone());
                params.iter().map(param).collect::<Vec<_>>()
            });
            (routine.name.as_str(), routine.kind, params)
        });
        let param = |name: &str, data_type: &str| (name.to_string(), data_type.to_string());
        let has_params = self.1 != Mysql51;
        let params = |params| has_params.then_some(params);
        assert_eq!(
            found.collect::<Vec<_>>(),
            [
                (
                    "isEligible",
                    RoutineKind::Function,
                    params(vec![param("age", "int"), param("bananas", "varchar")])
                ),
                ("no_parameters", RoutineKind::Procedure, params(vec![])),
                (
                    "proc_userdetails",
                    RoutineKind::Procedure,
                    params(vec![param("uid", "int")])
                ),
            ]
        );
        for routine in &routines {
            let script = self.0.db.routine_script(routine).await.unwrap();
            assert!(script.contains(&routine.name), "{script}");
        }
    }

    async fn keeps_question_marks(&self) {
        let rows = self
            .0
            .rows("SELECT CONCAT(\"A\", \"?\", \"B\") as a limit 1")
            .await;
        assert_eq!(texts(&rows, "a"), ["A?B"]);
    }

    async fn inserts_bits(&self) {
        self.0
            .sql("create table insertbits (id int primary key, thirtytwo bit(32), onebit bit(1))")
            .await;
        let bits = "b'00000000000000000000010000000000'";
        let new = row([
            ("id", 1.into()),
            ("onebit", "1".into()),
            ("thirtytwo", bits.into()),
        ]);
        self.insert("insertbits", vec![new]).await.unwrap();
        let rows = self.0.select("insertbits", TableQuery::default()).await;
        assert_eq!(rows.rows, [[Value::Int(1), bits.into(), Value::Int(1)]]);
    }

    async fn updates_bits(&self) {
        self.0
            .sql(
                "create table withbits (id int primary key, thirtytwo bit(32), onebit bit(1));
                insert into withbits values (1, 1, 1)",
            )
            .await;
        let bits = "b'00000000000000000000010000000000'";
        let updates = vec![
            update("withbits", keys([("id", 1)]), "onebit", "0".into()),
            update("withbits", keys([("id", 1)]), "thirtytwo", bits.into()),
        ];
        let saved = self
            .save(Changes {
                updates,
                ..Changes::default()
            })
            .await;
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[1].rows, [[Value::Int(1), bits.into(), Value::Int(0)]]);
    }

    async fn alters_unsigned_columns(&self) {
        self.0
            .sql("create table unsigned_integers (number int primary key)")
            .await;
        let spec = AlterTable {
            table: "unsigned_integers".into(),
            adds: vec![NewColumn {
                name: "tiny_number".into(),
                data_type: "tinyint unsigned".into(),
                nullable: true,
                ..NewColumn::default()
            }],
            changes: vec![(
                "number".into(),
                ColumnChange::DataType("int unsigned".into()),
            )],
            ..AlterTable::default()
        };
        self.0.db.alter_table(&spec).await.unwrap();
        let new = row([("number", (-1).into()), ("tiny_number", (-1).into())]);
        let result = self.insert("unsigned_integers", vec![new]).await;
        // The oldest version changes the value instead.
        assert_eq!(result.is_ok(), self.1 == Mysql51);
    }

    async fn inserts_values_as_bits(&self) {
        self.0
            .sql("create table bittable (id int, bitcol bit not null)")
            .await;
        let rows = vec![
            row([("id", 1.into()), ("bitcol", 0.into())]),
            row([("id", 2.into()), ("bitcol", true.into())]),
        ];
        self.insert("bittable", rows).await.unwrap();
        let rows = self.0.rows("select bitcol from bittable order by id").await;
        assert_eq!(rows.rows, [[Value::Int(0)], [Value::Int(1)]]);
    }

    async fn finds_binary_columns(&self) {
        self.0
            .sql(
                "create table binary_data_types (id int auto_increment primary key,
                    binary_fixed binary(16), binary_var varbinary(255), tiny_blob tinyblob,
                    regular_blob blob, medium_blob mediumblob, large_blob longblob);
                insert into binary_data_types (binary_fixed, binary_var, tiny_blob, regular_blob, medium_blob, large_blob)
                values (cast('small_value' as binary(16)), 'var_data', 'tiny', 'blob', 'medium', 'large')",
            )
            .await;
        let expected = [false, true, true, true, true, true, true];
        let columns = self.0.columns("binary_data_types").await;
        assert_eq!(
            columns
                .iter()
                .map(|column| column.binary)
                .collect::<Vec<_>>(),
            expected
        );
        let rows = self
            .0
            .select("binary_data_types", TableQuery::default())
            .await;
        assert_eq!(
            rows.fields
                .iter()
                .map(|field| field.binary)
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            rows.get(0, "binary_var"),
            Some(&Value::Bytes(b"var_data".to_vec()))
        );
    }

    async fn reads_index_prefixes(&self) {
        self.0
            .sql(
                "create table has_prefix_indexes (one text, two blob);
                create index text_index on has_prefix_indexes (one(10))",
            )
            .await;
        let table = TableRef::from("has_prefix_indexes");
        let prefix = async |index: usize| {
            self.0.db.list_indexes(&table).await.unwrap()[index].columns[0].prefix
        };
        assert_eq!(prefix(0).await, Some(10));
        let spec = AlterIndexes {
            table: table.clone(),
            adds: vec![NewIndex {
                name: Some("custom_prefix_index".into()),
                columns: vec![IndexColumn {
                    name: "two".into(),
                    prefix: Some(5),
                    ..IndexColumn::default()
                }],
                unique: false,
            }],
            ..AlterIndexes::default()
        };
        self.0.db.alter_indexes(&spec).await.unwrap();
        assert_eq!(prefix(1).await, Some(5));
    }

    async fn reads_binary_collation(&self) {
        if self.1 == Mysql51 {
            return;
        }
        self.0
            .sql(
                "create table binary_collation (id int(10) unsigned not null auto_increment primary key,
                    uuid char(14) character set utf8mb4 collate utf8mb4_bin not null unique,
                    name varchar(255) character set utf8mb4 collate utf8mb4_bin default null)
                    default charset=utf8mb4 collate=utf8mb4_unicode_520_ci;
                insert into binary_collation (id, uuid, name) values (3, 'HIVsRcGKkPFtW', 'lorem')",
            )
            .await;
        assert!(
            self.0
                .columns("binary_collation")
                .await
                .iter()
                .all(|column| !column.binary)
        );
        let rows = self
            .0
            .select("binary_collation", TableQuery::default())
            .await;
        assert!(rows.fields.iter().all(|field| !field.binary));
        assert_eq!(texts(&rows, "name"), ["lorem"]);
    }

    fn supports(&self, case: &Case) -> bool {
        match self.1 {
            Mysql51 => case.since == Mysql51,
            Mysql57 => case.since != Mysql8,
            Mysql8 | Mariadb => true,
        }
    }

    async fn check(&self, case: &Case) {
        if let Some((sql, expected)) = case.check {
            let last = self.0.sql(sql).await.pop().unwrap();
            let found = last.data.rows.concat();
            let found = found.iter().map(ToString::to_string).collect::<Vec<_>>();
            assert_eq!(found, expected, "{}", case.name);
        }
    }

    async fn reorders_columns(&self) {
        let cases: [(Case, &[usize]); 15] = [
            (
                case("not null", Mysql51,
                    "id int primary key, first_name varchar(100) not null, last_name varchar(100) not null, age int",
                    None),
                &[0, 2, 1, 3],
            ),
            (
                case("defaults", Mysql51,
                    "id int primary key, name varchar(100), status varchar(20) default 'active',
                    created_at timestamp default current_timestamp, score int default 0",
                    Some(("insert into t (id, name) values (1, 'Test'); select status, score from t", &["active", "0"]))),
                &[0, 2, 1, 3, 4],
            ),
            (
                case("auto_increment", Mysql51,
                    "name varchar(100), id int auto_increment primary key, email varchar(100)",
                    Some(("insert into t (name) values ('a'); insert into t (name) values ('b'); select id from t", &["1", "2"]))),
                &[1, 0, 2],
            ),
            (
                case("several attributes", Mysql51,
                    "id int auto_increment primary key, name varchar(100) not null,
                    status varchar(20) not null default 'pending', score int default 100, description text",
                    Some(("insert into t (name) values ('u'); select id, status, score, name from t", &["1", "pending", "100", "u"]))),
                &[0, 2, 3, 1, 4],
            ),
            (
                case("first", Mysql51,
                    "id int, name varchar(100) not null default 'unknown', age int",
                    Some(("insert into t (id, age) values (1, 25); select name from t", &["unknown"]))),
                &[1, 0, 2],
            ),
            (
                case("unsigned", Mysql51,
                    "id int unsigned not null, count int unsigned default 0, name varchar(100)", None),
                &[2, 0, 1],
            ),
            (
                case("everything", Mysql51,
                    "id int auto_increment primary key, email varchar(255) not null, username varchar(50) not null,
                    status enum('active', 'inactive') default 'active',
                    created_at timestamp default current_timestamp, updated_at timestamp null,
                    score int unsigned default 0",
                    Some(("insert into t (email, username) values ('a@b.c', 'u'); select status, score, updated_at from t",
                        &["active", "0", "NULL"]))),
                &[0, 2, 1, 6, 3, 5, 4],
            ),
            (
                case("generated stays", Mysql57,
                    "id int primary key, quantity int, price decimal(10, 2),
                    total decimal(10, 2) generated always as (quantity * price) stored, name varchar(100)",
                    Some(("insert into t (id, quantity, price) values (1, 5, 10.50); select total from t", &["52.50"]))),
                &[0, 4, 1, 2, 3],
            ),
            (
                case("stored moves", Mysql57,
                    "id int primary key, first_name varchar(50), last_name varchar(50),
                    full_name varchar(101) as (concat(first_name, ' ', last_name)) stored, email varchar(100)",
                    Some(("insert into t (id, first_name, last_name) values (1, 'John', 'Doe'); select full_name from t", &["John Doe"]))),
                &[0, 3, 1, 2, 4],
            ),
            (
                case("virtual moves", Mysql57,
                    "id int primary key, price decimal(10, 2), tax_rate decimal(5, 2),
                    tax_amount decimal(10, 2) as (price * tax_rate / 100) virtual, description text",
                    Some(("insert into t (id, price, tax_rate) values (1, 100, 8.5); select tax_amount from t", &["8.50"]))),
                &[0, 4, 1, 3, 2],
            ),
            (
                case("several generated", Mysql57,
                    "id int primary key, width decimal(10, 2), height decimal(10, 2), depth decimal(10, 2),
                    area decimal(10, 2) as (width * height) stored,
                    volume decimal(10, 2) as (width * height * depth) stored, name varchar(100)",
                    Some(("insert into t (id, width, height, depth) values (1, 10, 5, 2); select area, volume from t", &["50.00", "100.00"]))),
                &[0, 6, 1, 4, 2, 3, 5],
            ),
            (
                case("long expressions", Mysql57,
                    "id int primary key, status varchar(20), priority int, urgency int,
                    importance_score int as (priority * 2 + urgency * 3) stored,
                    is_critical varchar(3) as (if(priority > 8 and urgency > 8, 'Yes', 'No')) virtual",
                    Some(("insert into t (id, priority, urgency) values (1, 9, 9), (2, 5, 3);
                        select importance_score, is_critical from t order by id", &["45", "Yes", "19", "No"]))),
                &[0, 5, 1, 2, 3, 4],
            ),
            (
                case("comments", Mysql51,
                    "id int primary key comment 'Primary identifier', username varchar(50) not null comment 'User''s name',
                    email varchar(255) comment 'Contact email address',
                    created_at timestamp default current_timestamp comment 'Record creation time'",
                    None),
                &[0, 2, 1, 3],
            ),
            (
                case("on update", Mysql57,
                    "id int primary key, data varchar(100), created_at timestamp default current_timestamp,
                    updated_at timestamp default current_timestamp on update current_timestamp",
                    Some(("insert into t (id, updated_at) values (1, '2001-01-01'); update t set data = 'a';
                        select updated_at > '2002-01-01' from t", &["1"]))),
                &[0, 3, 1, 2],
            ),
            (
                case("zerofill", Mysql51,
                    "id int primary key, code int(5) zerofill, amount decimal(10,2), quantity int(3) zerofill", None),
                &[0, 3, 1, 2],
            ),
        ];
        let charsets = (
            case("collations", Mysql57,
                "id int primary key, name_utf8 varchar(100) character set utf8mb4 collate utf8mb4_unicode_ci,
                name_bin varchar(100) character set utf8mb4 collate utf8mb4_bin, description text",
                None),
            [0, 2, 3, 1].as_slice(),
        );
        for (case, order) in cases.into_iter().chain([charsets]) {
            if !self.supports(&case) {
                continue;
            }
            self.0
                .sql(&format!(
                    "drop table if exists t; create table t ({})",
                    case.columns
                ))
                .await;
            let before = self.0.columns("t").await;
            let spec = AlterTable {
                table: "t".into(),
                reorder: Some(
                    order
                        .iter()
                        .map(|index| before[*index].name.clone())
                        .collect(),
                ),
                ..AlterTable::default()
            };
            self.0
                .db
                .alter_table(&spec)
                .await
                .unwrap_or_else(|error| panic!("{}: {error}", case.name));
            // Nothing but the position may change.
            let expected = order.iter().zip(1..).map(|(index, position)| Column {
                position,
                ..before[*index].clone()
            });
            let after = self.0.columns("t").await;
            assert_eq!(after, expected.collect::<Vec<_>>(), "{}", case.name);
            self.check(&case).await;
        }
    }

    async fn alters_columns(&self) {
        use ColumnChange::*;
        let data_type = |data_type: &str| DataType(data_type.into());
        let rename = |name: &str| Rename(name.into());
        let cases: Vec<(Case, &str, Vec<ColumnChange>)> = vec![
            (
                case("type with collation", Mysql57,
                    "id int primary key, name varchar(100) character set utf8mb4 collate utf8mb4_unicode_ci", None),
                "name", vec![data_type("varchar(255)")],
            ),
            (
                case("name with collation", Mysql57,
                    "id int primary key, old_name varchar(100) character set utf8mb4 collate utf8mb4_bin", None),
                "old_name", vec![rename("new_name")],
            ),
            (
                case("used by generated", Mysql57,
                    "id int primary key, quantity int, price decimal(10, 2),
                    total decimal(10, 2) generated always as (quantity * price) stored",
                    Some(("insert into t (id, quantity, price) values (1, 5, 10.50); select total from t", &["52.50"]))),
                "quantity", vec![Nullable(false)],
            ),
            (
                case("type of generated", Mysql57,
                    "id int primary key, first_name varchar(50), last_name varchar(50),
                    full_name varchar(101) as (concat(first_name, ' ', last_name)) stored",
                    Some(("insert into t (id, first_name, last_name) values (1, 'John', 'Doe'); select full_name from t", &["John Doe"]))),
                "full_name", vec![data_type("varchar(200)")],
            ),
            (
                case("name of generated", Mysql57,
                    "id int primary key, width decimal(10, 2), height decimal(10, 2),
                    old_area decimal(10, 2) as (width * height) stored",
                    Some(("insert into t (id, width, height) values (1, 10, 5); select new_area from t", &["50.00"]))),
                "old_area", vec![rename("new_area")],
            ),
            (
                case("expression as default", Mysql8,
                    "id int primary key, uuid varchar(36) default (uuid()), name varchar(100)",
                    Some(("insert into t (id) values (1); select length(uuid) from t", &["36"]))),
                "uuid", vec![data_type("varchar(50)")],
            ),
            (
                case("name with expression as default", Mysql8,
                    "id int primary key, old_timestamp timestamp default (current_timestamp), name varchar(100)",
                    Some(("insert into t (id) values (1); select new_timestamp is null from t", &["0"]))),
                "old_timestamp", vec![rename("new_timestamp")],
            ),
            (
                case("several changes", Mysql57,
                    "id int primary key, old_name varchar(50) character set utf8mb4 collate utf8mb4_unicode_ci
                    default 'default' comment 'Old comment'",
                    Some(("insert into t (id) values (1); select new_name from t", &["new_default"]))),
                "old_name",
                vec![rename("new_name"), data_type("varchar(100)"), Nullable(false),
                    Default(Some("new_default".into())), Comment(Some("New comment".into()))],
            ),
            (
                case("auto_increment", Mysql51, "id int auto_increment primary key, name varchar(100)",
                    Some(("insert into t (name) values ('a'); insert into t (name) values ('b'); select id from t", &["1", "2"]))),
                "id", vec![data_type("bigint")],
            ),
            (
                case("on update", Mysql57,
                    "id int primary key, updated_at timestamp default current_timestamp on update current_timestamp, name varchar(100)",
                    Some(("insert into t (id, updated_at) values (1, '2001-01-01'); update t set name = 'a';
                        select updated_at > '2002-01-01' from t", &["1"]))),
                "updated_at", vec![Nullable(false)],
            ),
            (
                case("unsigned zerofill", Mysql51,
                    "id int primary key, code int(5) unsigned zerofill, name varchar(100)", None),
                "code", vec![Nullable(false)],
            ),
            (
                case("virtual", Mysql57,
                    "id int primary key, price decimal(10, 2), tax_rate decimal(5, 2),
                    tax_amount decimal(10, 2) as (price * tax_rate / 100) virtual",
                    Some(("insert into t (id, price, tax_rate) values (1, 100, 8.5); select tax_amount from t", &["8.50"]))),
                "tax_amount", vec![data_type("decimal(12,2)")],
            ),
            (
                case("enum", Mysql51,
                    "id int primary key, status enum('pending', 'active', 'inactive') default 'pending', name varchar(100)",
                    Some(("insert into t (id) values (1); select status from t", &["pending"]))),
                "status", vec![Comment(Some("User status".into()))],
            ),
            (
                case("indexed", Mysql51,
                    "id int primary key, email varchar(100), name varchar(100), key idx_email (email)", None),
                "email", vec![data_type("varchar(255)")],
            ),
            (
                case("next to foreign key", Mysql57,
                    "id int primary key, parent_id int unsigned, data varchar(100),
                    constraint fk_parent foreign key (parent_id) references addresses (id)", None),
                "data", vec![data_type("varchar(255)")],
            ),
            (
                case("set", Mysql51,
                    "id int primary key, permissions set('read', 'write', 'delete') default 'read', name varchar(100)",
                    Some(("insert into t values (1, 'read,write', 'a'); select permissions from t", &["read,write"]))),
                "permissions", vec![Nullable(false)],
            ),
            (
                case("check", Mysql8,
                    "id int primary key, age int, name varchar(100), constraint adult check (age >= 18)", None),
                "age", vec![data_type("smallint")],
            ),
            (
                case("json", Mysql57, "id int primary key, metadata json, name varchar(100)",
                    Some(("insert into t (id, metadata) values (1, '{\"count\":42}'); select json_extract(metadata, '$.count') from t", &["42"]))),
                "metadata", vec![Comment(Some("Stores user metadata".into()))],
            ),
            (
                case("primary key", Mysql51, "id int primary key, name varchar(100)", None),
                "id", vec![data_type("bigint")],
            ),
            (
                case("composite index", Mysql51,
                    "id int primary key, first_name varchar(100), last_name varchar(100), key idx_fullname (first_name, last_name)", None),
                "first_name", vec![data_type("varchar(150)")],
            ),
            (
                case("unique", Mysql51, "id int primary key, username varchar(50) unique, email varchar(100)", None),
                "username", vec![data_type("varchar(100)")],
            ),
        ];
        // It writes some types and defaults in another way.
        let plain = |column: &Column| Column {
            data_type: column.data_type.split('(').next().unwrap().into(),
            ..column.clone()
        };
        let table = TableRef::from("t");
        for (case, name, changes) in cases {
            if !self.supports(&case) {
                continue;
            }
            self.0
                .sql(&format!(
                    "drop table if exists t; create table t ({})",
                    case.columns
                ))
                .await;
            let mut expected = self.0.columns("t").await;
            let column = expected
                .iter_mut()
                .find(|column| column.name == name)
                .unwrap();
            for change in &changes {
                match change.clone() {
                    Rename(name) => column.name = name,
                    DataType(data_type) => column.data_type = data_type,
                    Default(default) => column.default = default,
                    Nullable(nullable) => column.nullable = nullable,
                    Comment(comment) => column.comment = comment,
                    Extra(extra) => column.extra = Some(extra),
                }
            }
            let indexes = self.0.db.list_indexes(&table).await.unwrap();
            let relations = self.0.db.outgoing_keys(&table).await.unwrap();
            let spec = AlterTable {
                table: table.clone(),
                changes: changes
                    .into_iter()
                    .map(|change| (name.into(), change))
                    .collect(),
                ..AlterTable::default()
            };
            self.0
                .db
                .alter_table(&spec)
                .await
                .unwrap_or_else(|error| panic!("{}: {error}", case.name));
            let after = self.0.columns("t").await;
            let after = after.iter().map(plain).collect::<Vec<_>>();
            assert_eq!(
                after,
                expected.iter().map(plain).collect::<Vec<_>>(),
                "{}",
                case.name
            );
            assert_eq!(
                self.0.db.list_indexes(&table).await.unwrap(),
                indexes,
                "{}",
                case.name
            );
            assert_eq!(
                self.0.db.outgoing_keys(&table).await.unwrap(),
                relations,
                "{}",
                case.name
            );
            self.check(&case).await;
        }
        if self.1 == Mysql8 || self.1 == Mariadb {
            self.0.sql("drop table t; create table t (id int primary key, age int, constraint adult check (age >= 18))").await;
            let spec = AlterTable {
                table: table.clone(),
                changes: vec![("age".into(), data_type("smallint"))],
                ..AlterTable::default()
            };
            self.0.db.alter_table(&spec).await.unwrap();
            let options = QueryOptions::default();
            assert!(
                self.0
                    .db
                    .query("insert into t values (1, 15)", &options)
                    .await
                    .is_err()
            );
        }
    }

    async fn renames_indexed_column(&self) {
        self.0.sql("drop table if exists t; create table t (id int primary key, old_email varchar(100), key idx_email (old_email))").await;
        let table = TableRef::from("t");
        let spec = AlterTable {
            table: table.clone(),
            changes: vec![("old_email".into(), ColumnChange::Rename("new_email".into()))],
            ..AlterTable::default()
        };
        self.0.db.alter_table(&spec).await.unwrap();
        let indexes = self.0.db.list_indexes(&table).await.unwrap();
        let index = indexes
            .iter()
            .find(|index| index.name == "idx_email")
            .unwrap();
        assert_eq!(index.columns[0].name, "new_email");
    }

    async fn reads_enums(&self) {
        self.0
            .sql("create table enums (a enum('it''s', 'b,c'), b varchar(10))")
            .await;
        let columns = self.0.columns("enums").await;
        let values = columns[0].enum_values.as_deref().unwrap();
        assert_eq!(values, ["it's", "b,c"]);
        assert_eq!(columns[1].enum_values, None);
    }

    async fn reads_foreign_key_actions(&self) {
        if self.1 == Mysql51 {
            return;
        }
        self.0
            .sql(
                "create table actions (id int primary key, address_id int unsigned, parent int,
                    constraint to_address foreign key (address_id) references addresses (id)
                        on update cascade on delete set null,
                    constraint to_self foreign key (parent) references actions (id))",
            )
            .await;
        let keys = self.0.db.outgoing_keys(&"actions".into()).await.unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].on_update.as_deref(), Some("CASCADE"));
        assert_eq!(keys[0].on_delete.as_deref(), Some("SET NULL"));
        let properties = self.0.db.table_properties(&"actions".into()).await.unwrap();
        assert_eq!(properties.relations, keys);
    }

    async fn reads_views_and_triggers(&self) {
        self.0
            .sql("create view some_people as select id, email from people")
            .await;
        let trigger =
            "create trigger before_job before insert on jobs for each row set new.job_name = 'x'";
        self.0.sql(trigger).await;
        let views = self.0.db.list_views(&NameFilter::default()).await.unwrap();
        assert_eq!(
            views
                .iter()
                .map(|view| view.name.as_str())
                .collect::<Vec<_>>(),
            ["some_people"]
        );
        assert!(!self.0.tables().await.contains(&views[0]));
        assert_eq!(self.0.columns("some_people").await.len(), 2);
        let view = views[0].table_ref();
        let script = self.0.db.view_script(&view, TableKind::View).await.unwrap();
        assert!(script.contains("VIEW `some_people`"), "{script}");
        assert_eq!(self.0.db.table_length(&view).await.unwrap(), 1);
        let triggers = self.0.db.list_triggers(&"jobs".into()).await.unwrap();
        assert_eq!(triggers.len(), 1);
        assert_eq!(triggers[0].timing.as_deref(), Some("BEFORE"));
        assert_eq!(triggers[0].manipulation.as_deref(), Some("INSERT"));
        assert_eq!(
            triggers[0].action.as_deref(),
            Some("set new.job_name = 'x'")
        );
        self.0
            .sql("drop trigger before_job; drop view some_people")
            .await;
    }

    async fn decodes_values(&self) {
        self.0
            .sql(
                "create table everything (big bigint unsigned, tiny tinyint, amount decimal(20, 4), ratio double,
                    small_ratio float, day date, moment datetime, clock time, born year, word varchar(20) character set utf8,
                    nothing int, list set('a', 'b'), few bit(4));
                insert into everything values (18446744073709551615, -5, 1234567890.1234, 0.1, 1.5, '2020-01-02',
                    '2020-01-02 03:04:05', '-12:00:01', 1999, 'žluť 漢', null, 'a,b', b'101')",
            )
            .await;
        let rows = self.0.rows("select * from everything").await;
        assert_eq!(
            rows.rows,
            [[
                Value::UInt(u64::MAX),
                Value::Int(-5),
                Value::Decimal("1234567890.1234".into()),
                Value::Float(0.1),
                Value::Float(1.5),
                "2020-01-02".into(),
                "2020-01-02 03:04:05".into(),
                "-12:00:01".into(),
                Value::Int(1999),
                "žluť 漢".into(),
                Value::Null,
                "a,b".into(),
                "b'0101'".into(),
            ]]
        );
        let types = rows
            .fields
            .iter()
            .map(|field| field.data_type.as_deref().unwrap());
        assert_eq!(
            types.collect::<Vec<_>>(),
            [
                "bigint", "tinyint", "decimal", "double", "float", "date", "datetime", "time",
                "year", "varchar", "int", "set", "bit",
            ]
        );
    }

    async fn reads_procedure_results(&self) {
        if self.1 == Mysql51 {
            // See `parts` in the driver.
            return;
        }
        let results = self.0.sql("call no_parameters(); select 3 as c").await;
        let names = results.iter().map(|result| {
            let field = result.data.fields.first().map(|field| field.name.as_str());
            (result.command.as_str(), field)
        });
        assert_eq!(
            names.collect::<Vec<_>>(),
            [
                ("CALL", Some("a")),
                ("CALL", Some("b")),
                ("CALL", None),
                ("SELECT", Some("c"))
            ]
        );
    }

    async fn ignores_comment_at_the_end(&self) {
        assert_eq!(self.0.sql("select 1; -- done").await.len(), 1);
        assert!(self.0.sql("-- nothing").await.is_empty());
        assert!(self.0.sql("").await.is_empty());
    }

    async fn explains_delimiter(&self) {
        let result = self
            .0
            .db
            .query("DELIMITER //\nselect 1//", &QueryOptions::default())
            .await;
        let error = result.unwrap_err().to_string();
        assert!(
            error.starts_with("DELIMITER is only supported in the command line client, "),
            "{error}"
        );
    }

    async fn undoes_script_in_transaction(&self) {
        if self.1 == Mysql51 {
            return;
        }
        let db = &self.0.db;
        self.0.sql("create table saved (id int primary key)").await;
        db.reserve(7).await.unwrap();
        db.begin(7).await.unwrap();
        let add = |ids: &[i64]| Changes {
            inserts: ids
                .iter()
                .map(|id| insert("saved", vec![row([("id", (*id).into())])]))
                .collect(),
            ..Changes::default()
        };
        db.apply_changes(&add(&[1]), Some(7)).await.unwrap();
        assert!(db.apply_changes(&add(&[2, 1]), Some(7)).await.is_err());
        db.commit(7).await.unwrap();
        db.release(7).await.unwrap();
        assert_eq!(
            self.0.rows("select id from saved").await.rows,
            [[Value::Int(1)]]
        );
    }

    async fn running(&self, text: &str) -> usize {
        let rows = self.0.rows("show full processlist").await;
        texts(&rows, "Info")
            .iter()
            .filter(|info| info.contains(text))
            .count()
    }

    async fn stops(&self, text: &str) {
        for _ in 0..50 {
            if self.running(text).await == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("{text} still runs");
    }

    async fn stops_unread_stream(&self) {
        let sql = "select a.id, 'unread' from organizations a join organizations b on a.id > b.id";
        let mut stream = self.0.db.stream(sql, 10).await.unwrap();
        assert_eq!(stream.next().await.unwrap().unwrap().len(), 10);
        assert_eq!(self.running("'unread' from").await, 1);
        drop(stream);
        self.stops("'unread' from").await;
    }

    async fn stops_dropped_query(&self) {
        let options = QueryOptions::default();
        let query = self.0.db.query("select sleep(30), 'dropped'", &options);
        assert!(
            tokio::time::timeout(Duration::from_millis(500), query)
                .await
                .is_err()
        );
        self.stops("'dropped'").await;
    }

    async fn limits_connections(&self) {
        let query = || async {
            self.0
                .rows("select connection_id() as id, sleep(0.05)")
                .await
        };
        let rows = futures_util::future::join_all((0..40).map(|_| query())).await;
        let mut ids = rows
            .iter()
            .flat_map(|rows| texts(rows, "id"))
            .collect::<Vec<_>>();
        ids.sort();
        ids.dedup();
        assert!(ids.len() <= Limits::default().max_connections, "{ids:?}");
    }

    async fn truncates_all(&self) {
        self.0.db.truncate_all(None).await.unwrap();
        for table in ["people", "addresses", "organizations"] {
            let rows = self
                .0
                .rows(&format!("select count(*) as n from {table}"))
                .await;
            assert_eq!(rows.rows, [[Value::Int(0)]]);
        }
    }
}

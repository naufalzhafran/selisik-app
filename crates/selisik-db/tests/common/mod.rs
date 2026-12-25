//! The tests every SQL database has to pass. They are a port of the Electron
//! app's `tests/lib/db.ts` and `clients/all.js`, and run in order on one
//! database, because filling it takes a while.

#![allow(dead_code)]

use futures_util::FutureExt;
use selisik_db::sql::Dialect;
use selisik_db::*;
use std::fmt::Write;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Suite {
    pub db: Arc<dyn Driver>,
    /// `false` for MySQL 5.1, whose tables have no transactions or foreign keys.
    pub transactions: bool,
    pub generated_columns: bool,
    /// Rows in the tables that a query cannot finish on in time.
    pub slow_query: &'static str,
}

/// Runs named tests and fails at the end, so that one failure does not hide others.
#[derive(Default)]
pub struct Report {
    failed: Vec<String>,
    passed: usize,
}

impl Report {
    pub async fn run(&mut self, name: &str, test: impl Future<Output = ()>) {
        let start = Instant::now();
        // One that waits for a lock would never end.
        let test = tokio::time::timeout(Duration::from_secs(60), test);
        let result = AssertUnwindSafe(test).catch_unwind().await;
        let time = start.elapsed().as_millis();
        match result {
            Ok(Ok(())) => {
                self.passed += 1;
                println!("  ok   {name} ({time} ms)");
            }
            Ok(Err(_)) | Err(_) => {
                self.failed.push(name.into());
                println!("  FAIL {name} ({time} ms)");
            }
        }
    }

    pub fn finish(self, database: &str) {
        println!(
            "{database}: {} passed, {} failed",
            self.passed,
            self.failed.len()
        );
        assert!(
            self.failed.is_empty(),
            "{database} failed: {:?}",
            self.failed
        );
    }
}

#[macro_export]
macro_rules! cases {
    ($report:expr, $suite:expr, $($name:ident),* $(,)?) => {
        $($report.run(stringify!($name), $suite.$name()).await;)*
    };
}

pub fn row<const N: usize>(values: [(&str, Value); N]) -> RowData {
    values.map(|(name, value)| (name.to_string(), value)).into()
}

pub fn insert(table: &str, rows: Vec<RowData>) -> Insert {
    Insert {
        table: table.into(),
        rows,
    }
}

pub fn keys<const N: usize>(values: [(&str, i64); N]) -> Vec<(String, Value)> {
    values
        .map(|(name, value)| (name.to_string(), value.into()))
        .into()
}

pub fn update(table: &str, keys: Vec<(String, Value)>, column: &str, value: Value) -> Update {
    Update {
        table: table.into(),
        keys,
        column: column.into(),
        value,
    }
}

/// A socket that leads to a port, because one in a container cannot be shared
/// with macOS.
#[cfg(unix)]
pub fn socket(path: std::path::PathBuf, port: u16) {
    let listener = tokio::net::UnixListener::bind(path).unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut server = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
                tokio::io::copy_bidirectional(&mut socket, &mut server).await
            });
        }
    });
}

fn delete(table: &str, keys: Vec<(String, Value)>) -> Delete {
    Delete {
        table: table.into(),
        keys,
    }
}

pub fn texts(rows: &Rows, column: &str) -> Vec<String> {
    rows.column(column)
        .iter()
        .map(ToString::to_string)
        .collect()
}

fn condition(column: &str, operator: Operator, values: &[&str]) -> Condition {
    Condition {
        column: column.into(),
        operator,
        values: values.iter().map(|value| Value::from(*value)).collect(),
        or: false,
    }
}

fn order(column: &str, direction: Direction) -> Vec<OrderBy> {
    vec![OrderBy {
        column: column.into(),
        direction,
    }]
}

fn names<'a>(items: impl IntoIterator<Item = &'a Table>) -> Vec<&'a str> {
    items.into_iter().map(|table| table.name.as_str()).collect()
}

const ORGANIZATIONS: &str =
    include_str!("../../../../apps/studio/tests/fixtures/organizations-100000.csv");

fn csv_line(line: &str) -> Vec<String> {
    let mut values = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(char) = chars.next() {
        let last = values.last_mut().unwrap();
        match char {
            '"' if quoted && chars.peek() == Some(&'"') => last.extend(chars.next()),
            '"' => quoted = !quoted,
            ',' if !quoted => values.push(String::new()),
            _ => last.push(char),
        }
    }
    values
}

impl Suite {
    pub fn dialect(&self) -> Dialect {
        self.db.dialect().unwrap()
    }

    fn default_schema(&self) -> NameFilter {
        self.db
            .default_schema()
            .map(NameFilter::name)
            .unwrap_or_default()
    }

    pub async fn sql(&self, sql: &str) -> Vec<QueryResult> {
        let result = self.db.query(sql, &QueryOptions::default()).await;
        result.unwrap_or_else(|error| panic!("{error}\n{sql}"))
    }

    pub async fn rows(&self, sql: &str) -> Rows {
        self.sql(sql).await.remove(0).data
    }

    async fn number(&self, sql: &str) -> i64 {
        let rows = self.rows(sql).await;
        rows.rows[0][0].to_string().parse().unwrap()
    }

    pub async fn tables(&self) -> Vec<Table> {
        self.db.list_tables(&self.default_schema()).await.unwrap()
    }

    pub async fn columns(&self, table: &str) -> Vec<Column> {
        self.db.list_columns(Some(&table.into())).await.unwrap()
    }

    pub async fn select(&self, table: &str, query: TableQuery) -> Rows {
        let query = TableQuery {
            table: table.into(),
            limit: query.limit.or(Some(10)),
            offset: query.offset.or(Some(0)),
            ..query
        };
        self.db.select(&query).await.unwrap()
    }

    /// Creates and fills the tables the tests use.
    pub async fn set_up(&self) {
        let q = |name: &str| self.dialect().quote(name);
        let (id, int, binary, time) = match self.dialect() {
            Dialect::Postgres => (
                "serial primary key",
                "integer",
                "bytea",
                "timestamptz not null default current_timestamp",
            ),
            Dialect::Mysql => (
                "int unsigned not null auto_increment primary key",
                "int unsigned",
                "varbinary(8)",
                "datetime",
            ),
            Dialect::Sqlite => (
                "integer not null primary key autoincrement",
                "integer",
                "blob",
                "datetime not null default current_timestamp",
            ),
        };
        let times = format!("created_at {time}, updated_at {time}");
        let mixed_case = q("MixedCase");
        let with_char = q("tablewith'char");
        let mut script = format!(
            "create table test_param (id {id}, data varchar(255) not null, is_draft integer not null);
            create table addresses (id {id}, {times}, street varchar(255), city varchar(255),
                state varchar(255), country varchar(255) not null);
            create table {mixed_case} (id {id}, bananas varchar(255));
            create table group_table (id {id}, select_col varchar(255));
            create table people (id {id}, {times}, firstname varchar(255), lastname varchar(255),
                email varchar(255) not null, address_id {int} not null,
                foreign key (address_id) references addresses (id));
            create table jobs (id {id}, {times}, job_name varchar(255) not null, hourly_rate decimal(8, 2));
            create table has_index (id {id}, foo integer);
            create index has_index_foo_idx on has_index (foo);
            create table people_jobs (person_id {int} not null, job_id {int} not null, {times},
                primary key (person_id, job_id),
                foreign key (person_id) references people (id),
                foreign key (job_id) references jobs (id));
            create table with_composite_pk (id1 {int} not null, id2 {int} not null, primary key (id1, id2));
            create table {with_char} (one {int} not null primary key);
            create table organizations (id {id}, organization_id varchar(255) not null,
                name varchar(255) not null, website varchar(255), country varchar(255) not null,
                description varchar(255) not null, founded integer not null,
                industry varchar(255) not null, number_of_employees integer not null);
            create table contains_binary (id integer not null primary key, bin {binary});
            create table composite_parent (parent_id1 integer not null, parent_id2 integer not null,
                name varchar(255) not null, primary key (parent_id1, parent_id2));
            create table composite_child (child_id integer not null primary key, ref_id1 integer not null,
                ref_id2 integer not null, description varchar(255),
                foreign key (ref_id1, ref_id2) references composite_parent (parent_id1, parent_id2));
            create table products (product_id integer not null primary key,
                product_name varchar(255) not null, price decimal(10, 2));
            create table orders (order_id integer not null primary key, product_id integer not null,
                quantity integer, foreign key (product_id) references products (product_id));
            create table order_items (item_id integer not null primary key, order_id integer not null,
                item_note varchar(255), foreign key (order_id) references orders (order_id));
            create table with_unique_constraint (id integer not null primary key,
                email varchar(200) unique, username varchar(255) not null);
            create table with_composite_unique (id integer not null primary key,
                first_name varchar(100), last_name varchar(100), unique (first_name, last_name));
            insert into addresses (country) values ('US');
            insert into {mixed_case} (bananas) values ('pears');
            insert into people (email, address_id) values ('foo@bar.com', 1);
            insert into jobs (job_name) values ('Programmer');
            insert into people_jobs (person_id, job_id) values (1, 1);
            insert into composite_parent values (1, 2, 'parent test');
            insert into composite_child values (1, 1, 2, 'child test');
            insert into test_param (data, is_draft) values ('River Song', 0), ('Rose Tyler', 1),
                ('Rose Tyler', 0), ('John Wick', 1), ('Neo', 0);"
        );
        if self.generated_columns {
            let expression = match self.dialect() {
                Dialect::Mysql => "concat(first_name, ' ', last_name)",
                _ => "first_name || ' ' || last_name",
            };
            let _ = write!(
                script,
                "create table with_generated_cols (id integer not null primary key,
                    first_name varchar(255), last_name varchar(255),
                    full_name varchar(511) generated always as ({expression}) stored);
                insert into with_generated_cols (id, first_name, last_name) values (1, 'Tom', 'Tester');"
            );
        }
        self.sql(&script).await;
    }

    async fn load_organizations(&self) {
        let mut lines = ORGANIZATIONS.lines();
        let columns = lines.next().unwrap();
        let rows = lines.map(|line| {
            let values = csv_line(line);
            let values = values.iter().map(|value| self.dialect().text(value));
            format!("({})", values.collect::<Vec<_>>().join(","))
        });
        let rows = rows.collect::<Vec<_>>();
        let inserts = rows.chunks(2000).map(|rows| {
            format!(
                "insert into organizations ({columns}) values {}",
                rows.join(",")
            )
        });
        for batch in inserts.collect::<Vec<_>>().chunks(10) {
            for sql in batch {
                self.db.run_in_transaction(sql, None).await.unwrap();
            }
        }
        if self.dialect() == Dialect::Postgres {
            self.sql("select setval('organizations_id_seq', 100000)")
                .await;
        }
    }

    /// Everything that a writable connection has to do.
    pub async fn run_common(&self, report: &mut Report) {
        report
            .run("load_organizations", self.load_organizations())
            .await;
        cases!(
            report,
            self,
            version,
            lists_tables,
            filters_schemas,
            lists_indexes,
            lists_columns,
            views_table,
            links_quoted_names,
            links_one_table,
            streams,
            queries,
            reuses_connections,
            limits_rows,
            selects_columns,
            filters_rows,
            counts_filtered_rows,
            filters_ignoring_case,
            lists_triggers,
            finds_primary_keys,
            finds_unique_keys,
            finds_composite_keys,
            finds_incoming_keys,
            reads_properties,
            lists_generated_columns,
            writes_scripts,
            lists_charsets,
            reads_empty_table,
            drops_table,
            refuses_bad_names,
            creates_database,
            truncates_table,
            duplicates_table,
            upserts,
            alters_columns_in_place,
            adds_and_drops_columns,
            alters_table,
            alters_indexes,
            renames,
            changes_rows,
            undoes_failed_changes,
            changes_rows_with_composite_key,
            writes_nulls_and_defaults,
            sets_description,
            alters_relations,
            cancels_query,
            writes_change_sql,
            writes_select_sql,
            creates_table,
            handles_binary,
            runs_streamed_query_once,
            replaces_params,
            reports_error_position,
            isolates_transactions,
            applies_changes_in_transactions,
            runs_batches,
            refuses_writes_on_request,
        );
    }

    async fn runs_batches(&self) {
        if !self.transactions {
            return;
        }
        self.sql("create table batches (id int primary key, name varchar(9))")
            .await;
        let columns = self.db.list_columns(Some(&"batches".into())).await.unwrap();
        let row = |id: i64| {
            let row = [("id".into(), id.into()), ("name".into(), "it's".into())];
            let rows = Insert {
                table: "batches".into(),
                rows: vec![row.into()],
            };
            Batch::Run(self.db.insert_sql(rows, &columns).unwrap().unwrap())
        };
        let send = async |batches: Vec<Batch>| {
            let (sender, receiver) = tokio::sync::mpsc::channel(1);
            let send = async move {
                for batch in batches {
                    // The other side stops at an error.
                    if sender.send(batch).await.is_err() {
                        break;
                    }
                }
            };
            tokio::join!(self.db.run_batches(receiver), send).0
        };
        let count = async || {
            let count = self.db.count(&"batches".into(), &Filter::default()).await;
            count.unwrap()
        };
        assert!(!send(vec![row(1), row(2)]).await.unwrap());
        assert_eq!(count().await, 0);
        assert!(send(vec![row(1), row(1), Batch::Commit]).await.is_err());
        assert_eq!(count().await, 0);
        assert!(send(vec![row(1), row(2), Batch::Commit]).await.unwrap());
        assert_eq!(count().await, 2);
    }

    async fn version(&self) {
        assert!(!self.db.version().is_empty());
    }

    async fn lists_tables(&self) {
        let tables = self.tables().await;
        let names = names(&tables);
        for name in [
            "people",
            "people_jobs",
            "addresses",
            "group_table",
            "jobs",
            "has_index",
            "with_composite_pk",
            "MixedCase",
            "tablewith'char",
        ] {
            assert!(names.contains(&name), "{name} is not in {names:?}");
        }
        assert_eq!(self.columns("people").await.len(), 7);
    }

    async fn filters_schemas(&self) {
        let Some(schema) = self.db.default_schema() else {
            return;
        };
        assert!(
            self.tables()
                .await
                .iter()
                .all(|table| table.schema.as_deref() == Some(schema))
        );
        let missing = NameFilter::name("missing_schema");
        assert!(self.db.list_tables(&missing).await.unwrap().is_empty());
        let only = NameFilter {
            only: vec![schema.into()],
            ..NameFilter::default()
        };
        assert_eq!(self.db.list_schemas(&only).await.unwrap(), [schema]);
    }

    async fn lists_indexes(&self) {
        let indexes = self.db.list_indexes(&"has_index".into()).await.unwrap();
        let index = indexes
            .iter()
            .find(|index| index.name == "has_index_foo_idx")
            .unwrap();
        assert_eq!(index.columns[0].name, "foo");
        assert!(!index.unique && !index.primary);
    }

    async fn lists_columns(&self) {
        let all = self.db.list_columns(None).await.unwrap();
        assert_eq!(
            all.iter()
                .filter(|column| column.table == "group_table")
                .count(),
            2
        );
        let columns = self.columns("MixedCase").await;
        let defaults = columns
            .iter()
            .map(|column| column.has_default)
            .collect::<Vec<_>>();
        assert_eq!(defaults, [self.dialect() != Dialect::Sqlite, false]);
        assert_eq!(
            columns
                .iter()
                .map(|column| column.position)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert!(!columns[0].nullable && columns[1].nullable);
    }

    async fn views_table(&self) {
        for table in ["group_table", "MixedCase"] {
            let keys = self.db.primary_keys(&table.into()).await.unwrap();
            assert_eq!(
                keys,
                [PrimaryKeyColumn {
                    name: "id".into(),
                    position: 1
                }]
            );
        }
        let view = async |direction, offset, limit| {
            let query = TableQuery {
                order: order("select_col", direction),
                limit: Some(limit),
                offset: Some(offset),
                ..TableQuery::default()
            };
            texts(&self.select("group_table", query).await, "select_col")
        };
        assert!(view(Direction::Asc, 0, 10).await.is_empty());
        self.sql("insert into group_table (select_col) values ('bar'), ('abc')")
            .await;
        assert_eq!(view(Direction::Asc, 0, 10).await, ["abc", "bar"]);
        assert_eq!(view(Direction::Desc, 0, 10).await, ["bar", "abc"]);
        assert_eq!(view(Direction::Desc, 0, 1).await, ["bar"]);
        assert_eq!(view(Direction::Desc, 1, 10).await, ["abc"]);
        let rows = self.select("MixedCase", TableQuery::default()).await;
        assert_eq!(texts(&rows, "bananas"), ["pears"]);
        self.sql("delete from group_table").await;
    }

    async fn result_columns(&self, sql: &str) -> Vec<edit::ResultColumn> {
        let fields = self.rows(sql).await.fields;
        let columns = edit::result_columns(&*self.db, sql, &fields).await.unwrap();
        assert_eq!(columns.len(), fields.len());
        columns
    }

    async fn links_quoted_names(&self) {
        let q = |name| self.dialect().quote(name);
        let sql = format!(
            "SELECT a.{country}, a.{id} AS aid, p.* FROM {people} p JOIN {addresses} a ON p.{address} = a.{id}",
            country = q("country"),
            id = q("id"),
            people = q("people"),
            addresses = q("addresses"),
            address = q("address_id"),
        );
        let columns = self.result_columns(&sql).await;
        let find = |table: &str, name: &str| {
            let found = columns.iter().find(|column| {
                let source = column.source.as_ref();
                source
                    .is_some_and(|source| source.table.name == table && source.column.name == name)
            });
            found.unwrap()
        };
        assert!(find("addresses", "country").is_editable());
        let id = find("people", "id");
        assert!(id.source.as_ref().unwrap().primary_key && !id.is_editable());
        assert!(find("people", "firstname").is_editable());
    }

    async fn links_one_table(&self) {
        let columns = self.result_columns("SELECT * FROM group_table").await;
        assert!(!columns[0].is_editable() && columns[1].is_editable());
    }

    async fn streams(&self) {
        let query = TableQuery {
            table: "organizations".into(),
            ..TableQuery::default()
        };
        let mut stream = self.db.select_stream(&query, 389).await.unwrap();
        assert_eq!(stream.total_rows, Some(100_000));
        let names = stream
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "id",
                "organization_id",
                "name",
                "website",
                "country",
                "description",
                "founded",
                "industry",
                "number_of_employees"
            ]
        );
        assert_eq!(stream.next().await.unwrap().unwrap().len(), 389);
        // Stops without reading the rest.
        drop(stream);
        let mut stream = self.db.select_stream(&query, 1000).await.unwrap();
        let mut count = 0;
        while let Some(rows) = stream.next().await {
            count += rows.unwrap().len();
        }
        assert_eq!(count, 100_000);
        assert!(
            self.db
                .stream("select * from missing_table", 10)
                .await
                .is_err()
        );
    }

    async fn queries(&self) {
        self.sql("create table one_record (one integer primary key)")
            .await;
        self.sql("insert into one_record values (1)").await;
        let result = self
            .sql("select 'a' as total, 'b' as total from one_record")
            .await
            .remove(0);
        assert_eq!(result.data.rows, [["a".into(), "b".into()]]);
        assert_eq!(result.data.fields[1].name, "total");
        assert_eq!((result.row_count, result.command.as_str()), (1, "SELECT"));
        let script = "select 'a' as a from one_record; insert into one_record values (2);\n\
            update one_record set one = one + 10 where one > 5; select 'b' as b, 7 as n where 1 = 0";
        let results = self.sql(&script.replace(" where 1 = 0", "")).await;
        assert_eq!(results.len(), 4);
        assert_eq!(results[0].data.rows, [["a".into()]]);
        assert_eq!(results[1].affected_rows, Some(1));
        assert_eq!(results[2].affected_rows, Some(0));
        assert_eq!(results[3].data.rows, [["b".into(), Value::Int(7)]]);
        assert_eq!(results[3].text, "select 'b' as b, 7 as n");
        assert!(self.sql("-- nothing").await.is_empty());
    }

    async fn reuses_connections(&self) {
        for _ in 0..50 {
            assert!(!self.sql("select * from one_record").await.is_empty());
        }
        let query = || self.rows("select * from one_record");
        futures_util::future::join_all((0..50).map(|_| query())).await;
    }

    async fn limits_rows(&self) {
        let options = QueryOptions {
            max_rows: Some(3),
            ..QueryOptions::default()
        };
        let result = self
            .db
            .query("select * from organizations", &options)
            .await
            .unwrap();
        assert_eq!(
            (result[0].data.rows.len(), result[0].row_count),
            (3, 100_000)
        );
    }

    async fn selects_columns(&self) {
        let rows = self.select("people_jobs", TableQuery::default()).await;
        assert_eq!(rows.get(0, "person_id"), Some(&Value::Int(1)));
        assert!(rows.get(0, "updated_at").is_some());
        let query = TableQuery {
            columns: vec!["job_id".into(), "person_id".into()],
            ..TableQuery::default()
        };
        let rows = self.select("people_jobs", query).await;
        assert_eq!(rows.rows, [[Value::Int(1), Value::Int(1)]]);
    }

    async fn filters_rows(&self) {
        let table = self.dialect().quote("MixedCase");
        self.sql(&format!("insert into {table} (bananas) values ('cheese')"))
            .await;
        let bananas = async |filter| {
            let query = TableQuery {
                filter,
                order: order("bananas", Direction::Desc),
                ..TableQuery::default()
            };
            texts(&self.select("MixedCase", query).await, "bananas")
        };
        let one = |operator, values: &[&str]| {
            Filter::Conditions(vec![condition("bananas", operator, values)])
        };
        assert_eq!(bananas(one(Operator::Equal, &["pears"])).await, ["pears"]);
        assert_eq!(bananas(one(Operator::In, &["pears"])).await, ["pears"]);
        assert!(bananas(one(Operator::In, &["apples"])).await.is_empty());
        assert!(bananas(one(Operator::In, &[])).await.is_empty());
        assert_eq!(
            bananas(one(Operator::In, &["pears", "cheese"])).await,
            ["pears", "cheese"]
        );
        assert_eq!(bananas(one(Operator::NotIn, &["cheese"])).await, ["pears"]);
        assert!(bananas(one(Operator::IsNull, &[])).await.is_empty());
        assert_eq!(bananas(one(Operator::IsNotNull, &[])).await.len(), 2);
        assert_eq!(
            bananas(Filter::Sql("bananas = 'pears'".into())).await,
            ["pears"]
        );
        self.sql(&format!("delete from {table} where bananas = 'cheese'"))
            .await;
    }

    async fn create_test_inserts(&self) {
        self.sql(
            "drop table if exists test_inserts;
            create table test_inserts (id integer not null primary key,
                first_name varchar(255), last_name varchar(255))",
        )
        .await;
    }

    async fn counts_filtered_rows(&self) {
        self.create_test_inserts().await;
        self.sql(
            "insert into test_inserts values (1, 'Alice', 'Smith'), (2, 'Bob', 'Jones'),
                (3, 'Charlie', 'Smith'), (4, 'Diana', 'Brown'), (5, 'Eve', 'Smith')",
        )
        .await;
        for (filter, expected) in [
            ("last_name = 'Smith'", Some(3)),
            ("id > 3", Some(2)),
            ("first_name = 'NonExistent'", Some(0)),
            ("", Some(5)),
            ("invalid filter syntax!!!", None),
        ] {
            let count = self
                .db
                .count(&"test_inserts".into(), &Filter::Sql(filter.into()))
                .await;
            assert_eq!(count.ok(), expected, "{filter}");
        }
    }

    async fn filters_ignoring_case(&self) {
        assert_eq!(
            self.db.features().ilike,
            self.dialect() == Dialect::Postgres
        );
        if !self.db.features().ilike {
            return;
        }
        self.sql(
            "drop table if exists filter_type_test;
            create table filter_type_test (id integer primary key, name varchar(255), description varchar(255));
            insert into filter_type_test values (1, 'Apple', 'A RED fruit'), (2, 'BANANA', 'A yellow fruit'),
                (3, 'Cherry', 'A red BERRY'), (4, 'orange', 'An ORANGE citrus')",
        )
        .await;
        for (column, operator, value, expected) in [
            ("name", Operator::Ilike, "apple", vec!["1"]),
            ("description", Operator::Ilike, "%fruit%", vec!["1", "2"]),
            ("description", Operator::NotIlike, "%red%", vec!["2", "4"]),
            ("name", Operator::Like, "apple", vec![]),
        ] {
            let query = TableQuery {
                filter: Filter::Conditions(vec![condition(column, operator, &[value])]),
                order: order("id", Direction::Asc),
                ..TableQuery::default()
            };
            assert_eq!(
                texts(&self.select("filter_type_test", query).await, "id"),
                expected
            );
        }
    }

    async fn lists_triggers(&self) {
        assert!(
            self.db
                .list_triggers(&"MixedCase".into())
                .await
                .unwrap()
                .is_empty()
        );
    }

    async fn finds_primary_keys(&self) {
        for (table, expected) in [
            ("people", vec!["id"]),
            ("tablewith'char", vec!["one"]),
            ("with_composite_pk", vec!["id1", "id2"]),
        ] {
            let keys = self.db.primary_keys(&table.into()).await.unwrap();
            assert_eq!(
                keys.iter().map(|key| &key.name).collect::<Vec<_>>(),
                expected
            );
        }
    }

    async fn finds_unique_keys(&self) {
        for (table, expected) in [
            ("with_unique_constraint", vec!["email"]),
            ("with_composite_unique", vec!["first_name", "last_name"]),
        ] {
            let mut indexes = self.db.list_indexes(&table.into()).await.unwrap();
            indexes.retain(|index| index.unique && !index.primary);
            assert_eq!(indexes.len(), 1);
            let columns = indexes[0].columns.iter().map(|column| &column.name);
            assert_eq!(columns.collect::<Vec<_>>(), expected);
        }
    }

    async fn finds_composite_keys(&self) {
        if !self.transactions {
            return;
        }
        let outgoing = self
            .db
            .outgoing_keys(&"composite_child".into())
            .await
            .unwrap();
        let incoming = self
            .db
            .incoming_keys(&"composite_parent".into())
            .await
            .unwrap();
        for keys in [outgoing, incoming] {
            assert_eq!(keys.len(), 1);
            assert_eq!(keys[0].from_columns, ["ref_id1", "ref_id2"]);
            assert_eq!(keys[0].to_columns, ["parent_id1", "parent_id2"]);
            assert_eq!(keys[0].from.name, "composite_child");
            assert_eq!(keys[0].to.name, "composite_parent");
        }
    }

    async fn finds_incoming_keys(&self) {
        if !self.transactions {
            return;
        }
        let describe = |keys: Vec<ForeignKey>| {
            let key = |key: &ForeignKey| {
                let from = format!("{}.{}", key.from.name, key.from_columns.join("+"));
                format!("{from} -> {}.{}", key.to.name, key.to_columns.join("+"))
            };
            keys.iter().map(key).collect::<Vec<_>>()
        };
        let incoming =
            async |table: &str| describe(self.db.incoming_keys(&table.into()).await.unwrap());
        assert_eq!(
            incoming("products").await,
            ["orders.product_id -> products.product_id"]
        );
        let items = "order_items.order_id -> orders.order_id";
        assert_eq!(incoming("orders").await, [items]);
        assert!(incoming("order_items").await.is_empty());
        let outgoing = self.db.outgoing_keys(&"order_items".into()).await.unwrap();
        assert_eq!(describe(outgoing), [items]);
    }

    async fn reads_properties(&self) {
        let properties = self.db.table_properties(&"orders".into()).await.unwrap();
        assert!(properties.warnings.is_empty());
        if self.transactions {
            // Only its own, not those that refer to it.
            assert_eq!(properties.relations.len(), 1);
        }
        let properties = self.db.table_properties(&"has_index".into()).await.unwrap();
        assert!(
            properties
                .indexes
                .iter()
                .any(|index| index.name == "has_index_foo_idx")
        );
    }

    async fn lists_generated_columns(&self) {
        if !self.generated_columns {
            return;
        }
        let columns = self.columns("with_generated_cols").await;
        let generated = columns
            .iter()
            .map(|column| (column.name.as_str(), column.generated));
        assert_eq!(
            generated.collect::<Vec<_>>(),
            [
                ("id", false),
                ("first_name", false),
                ("last_name", false),
                ("full_name", true)
            ]
        );
        let rows = self
            .select("with_generated_cols", TableQuery::default())
            .await;
        assert_eq!(texts(&rows, "full_name"), ["Tom Tester"]);
    }

    async fn writes_scripts(&self) {
        let script = self.db.table_script(&"group_table".into()).await.unwrap();
        assert!(script.to_lowercase().contains("create table"), "{script}");
        self.sql("create view script_view as select id from group_table")
            .await;
        let views = self.db.list_views(&self.default_schema()).await.unwrap();
        assert!(names(&views).contains(&"script_view"));
        let view = views
            .iter()
            .find(|view| view.name == "script_view")
            .unwrap();
        assert_eq!(self.columns("script_view").await.len(), 1);
        let script = self
            .db
            .view_script(&view.table_ref(), view.kind)
            .await
            .unwrap();
        assert!(script.to_lowercase().contains("view"), "{script}");
        self.db
            .drop_element(&view.table_ref(), Element::View)
            .await
            .unwrap();
        self.db.list_routines(&self.default_schema()).await.unwrap();
    }

    async fn lists_charsets(&self) {
        let charsets = self.db.list_charsets().await.unwrap();
        let default = self.db.default_charset().await.unwrap();
        if self.dialect() == Dialect::Sqlite {
            assert!(charsets.is_empty() && default.is_none());
            return;
        }
        let default = default.unwrap();
        assert!(
            charsets.contains(&default),
            "{default} is not in {charsets:?}"
        );
        let collations = self.db.list_collations(&default).await.unwrap();
        assert_eq!(collations.is_empty(), self.dialect() == Dialect::Postgres);
    }

    async fn reads_empty_table(&self) {
        self.sql("create table empty_state_test (id integer primary key, name varchar(255))")
            .await;
        let rows = self.select("empty_state_test", TableQuery::default()).await;
        assert_eq!((rows.rows.len(), rows.fields.len()), (0, 2));
        assert_eq!(
            self.db
                .table_length(&"empty_state_test".into())
                .await
                .unwrap(),
            0
        );
    }

    async fn drops_table(&self) {
        self.create_test_inserts().await;
        let before = self.tables().await.len();
        self.db
            .drop_element(&"test_inserts".into(), Element::Table)
            .await
            .unwrap();
        assert_eq!(self.tables().await.len(), before - 1);
    }

    /// A name must never be read as SQL.
    async fn refuses_bad_names(&self) {
        self.create_test_inserts().await;
        let before = self.tables().await;
        for name in [
            "test_inserts\"drop table test_inserts\"",
            "test_inserts'drop table test_inserts'",
            "test_inserts`drop table test_inserts`",
            "test_inserts; drop table test_inserts",
        ] {
            assert!(
                self.db
                    .drop_element(&name.into(), Element::Table)
                    .await
                    .is_err()
            );
            assert!(self.db.truncate(&name.into()).await.is_err());
            assert!(self.db.duplicate(&name.into(), "copy").await.is_err());
            let _ = self.db.list_columns(Some(&name.into())).await;
            let _ = self.db.table_properties(&name.into()).await;
        }
        assert_eq!(self.tables().await, before);
    }

    async fn creates_database(&self) {
        let all = NameFilter::default();
        let databases = || self.db.list_databases(&all);
        let before = databases().await.unwrap();
        let charset = match self.dialect() {
            Dialect::Postgres => "UTF8",
            _ => "utf8",
        };
        if self.dialect() != Dialect::Sqlite {
            let bad = self
                .db
                .create_database("not a database name()", "idfk", "none")
                .await;
            assert!(bad.is_err());
            assert_eq!(databases().await.unwrap().len(), before.len());
        }
        if self.dialect() == Dialect::Sqlite && before == [":memory:"] {
            // This would leave a file in the current folder.
            return;
        }
        let created = self
            .db
            .create_database("new-db_2", charset, "utf8_general_ci")
            .await
            .unwrap();
        if self.dialect() == Dialect::Sqlite {
            assert!(created.ends_with("new-db_2.db") && std::path::Path::new(&created).exists());
        } else {
            assert!(databases().await.unwrap().contains(&"new-db_2".to_string()));
            self.db
                .drop_element(&"new-db_2".into(), Element::Database)
                .await
                .unwrap();
        }
    }

    async fn truncates_table(&self) {
        self.sql("insert into group_table (select_col) values ('something'), ('something')")
            .await;
        self.db.truncate(&"group_table".into()).await.unwrap();
        assert_eq!(self.number("select count(*) from group_table").await, 0);
    }

    async fn duplicates_table(&self) {
        self.sql("insert into group_table (select_col) values ('a'), ('b')")
            .await;
        let before = self.tables().await.len();
        self.db
            .duplicate(&"group_table".into(), "group_copy")
            .await
            .unwrap();
        assert_eq!(self.tables().await.len(), before + 1);
        assert_eq!(self.number("select count(*) from group_copy").await, 2);
        assert!(
            self.db
                .duplicate(&"missing".into(), "missing_copy")
                .await
                .is_err()
        );
        assert_eq!(self.tables().await.len(), before + 1);
        self.sql("delete from group_table; drop table group_copy")
            .await;
    }

    /// PostgreSQL has this since 9.5.
    async fn upserts(&self) {
        if self.db.version().starts_with("PostgreSQL 9.") {
            return;
        }
        self.sql(
            "create table importstuff (name varchar(100) not null primary key, hat varchar(255))",
        )
        .await;
        let hats = |hat: &str| {
            let names = ["biff", "spud", "chuck", "lou"].into_iter();
            names
                .map(|name| row([("name", name.into()), ("hat", hat.into())]))
                .collect()
        };
        let keys = ["name".to_string()];
        for hat in ["fez", "beret"] {
            let sql =
                sql::upsert(self.dialect(), &insert("importstuff", hats(hat)), &keys).unwrap();
            self.db.run_in_transaction(&sql, None).await.unwrap();
            let count = format!("select count(*) from importstuff where hat = '{hat}'");
            assert_eq!(self.number(&count).await, 4);
        }
        if self.transactions {
            let sql = "delete from importstuff; insert into missing_table values (1)";
            assert!(self.db.run_in_transaction(sql, None).await.is_err());
            assert_eq!(self.number("select count(*) from importstuff").await, 4);
        }
    }

    async fn alters_columns_in_place(&self) {
        self.sql(
            "create table alter_test (id varchar(100) not null primary key, first_name varchar(255) null,
                last_name varchar(255) default 'Rath''bone' not null, age varchar(255) default '8' null)",
        )
        .await;
        let mut spec = AlterTable {
            table: "alter_test".into(),
            changes: vec![(
                "last_name".into(),
                ColumnChange::Rename("family_name".into()),
            )],
            ..AlterTable::default()
        };
        self.db.alter_table(&spec).await.unwrap();
        assert_eq!(self.columns("alter_test").await[2].name, "family_name");
        spec.changes = vec![(
            "family_name".into(),
            ColumnChange::Rename("last_name".into()),
        )];
        self.db.alter_table(&spec).await.unwrap();
        assert_eq!(self.columns("alter_test").await[2].name, "last_name");
    }

    async fn adds_and_drops_columns(&self) {
        let char = |name: &str| NewColumn {
            name: name.into(),
            data_type: "char".into(),
            nullable: true,
            ..NewColumn::default()
        };
        let id = NewColumn {
            name: "name".into(),
            data_type: "autoincrement".into(),
            primary_key: true,
            ..NewColumn::default()
        };
        let table = TableRef::from("add_drop_test");
        self.db.create_table(&table, &[id]).await.unwrap();
        for (adds, drops, expected) in [
            (vec!["one"], vec![], vec!["name", "one"]),
            (
                vec!["two", "three"],
                vec!["one"],
                vec!["name", "two", "three"],
            ),
            (vec![], vec!["two", "three"], vec!["name"]),
        ] {
            let spec = AlterTable {
                table: table.clone(),
                adds: adds.into_iter().map(char).collect(),
                drops: drops.into_iter().map(Into::into).collect(),
                ..AlterTable::default()
            };
            self.db.alter_table(&spec).await.unwrap();
            let columns = self.columns("add_drop_test").await;
            assert_eq!(
                columns
                    .iter()
                    .map(|column| &column.name)
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }

    async fn alters_table(&self) {
        let change = |name: &str, change| (name.to_string(), change);
        let spec = AlterTable {
            table: "alter_test".into(),
            changes: vec![
                change("last_name", ColumnChange::Rename("family_name".into())),
                change("first_name", ColumnChange::DataType("varchar(256)".into())),
                change(
                    "first_name",
                    ColumnChange::Default(Some("'Foo''bar'".into())),
                ),
                change("age", ColumnChange::Nullable(false)),
                change("age", ColumnChange::Default(Some("'99'".into()))),
                change("age", ColumnChange::DataType("varchar(256)".into())),
            ],
            ..AlterTable::default()
        };
        if self.dialect() == Dialect::Sqlite {
            assert!(matches!(
                self.db.alter_table(&spec).await,
                Err(Error::NotSupported)
            ));
            return;
        }
        self.db.alter_table(&spec).await.unwrap();
        let default = |text: &str| match self.dialect() {
            Dialect::Postgres => format!("'{}'::character varying", text.replace('\'', "''")),
            _ => text.into(),
        };
        let columns = self.columns("alter_test").await.into_iter();
        let columns = columns.map(|column| {
            (
                column.name,
                column.data_type,
                column.nullable,
                column.default,
            )
        });
        let expected = [
            ("id", "varchar(100)", false, None),
            ("first_name", "varchar(256)", true, Some("Foo'bar")),
            ("family_name", "varchar(255)", false, Some("Rath'bone")),
            ("age", "varchar(256)", false, Some("99")),
        ];
        let expected = expected.map(|(name, data_type, nullable, text)| {
            (
                name.to_string(),
                data_type.to_string(),
                nullable,
                text.map(default),
            )
        });
        assert_eq!(columns.collect::<Vec<_>>(), expected);
    }

    async fn alters_indexes(&self) {
        self.sql("create table index_test (id integer not null primary key, index_me integer, me_too integer)")
            .await;
        let new = |name: &str, column: &str| NewIndex {
            name: Some(name.into()),
            columns: vec![IndexColumn {
                name: column.into(),
                ..IndexColumn::default()
            }],
            unique: false,
        };
        let table = TableRef::from("index_test");
        for (adds, drops, expected) in [
            (new("it_idx", "index_me"), vec![], ("it_idx", "index_me")),
            (
                new("it_idx2", "me_too"),
                vec!["it_idx".into()],
                ("it_idx2", "me_too"),
            ),
        ] {
            let spec = AlterIndexes {
                table: table.clone(),
                adds: vec![adds],
                drops,
            };
            self.db.alter_indexes(&spec).await.unwrap();
            let mut indexes = self.db.list_indexes(&table).await.unwrap();
            indexes.retain(|index| !index.primary);
            assert_eq!(indexes.len(), 1);
            let index = (
                indexes[0].name.as_str(),
                indexes[0].columns[0].name.as_str(),
            );
            assert_eq!(index, expected);
        }
    }

    async fn renames(&self) {
        let dialect = self.dialect();
        if dialect == Dialect::Postgres {
            self.sql("create schema rename_schema").await;
            self.db
                .rename(&"rename_schema".into(), Element::Schema, "renamed_schema")
                .await
                .unwrap();
            let schemas = self.db.list_schemas(&NameFilter::default()).await.unwrap();
            assert!(schemas.contains(&"renamed_schema".to_string()));
        }
        self.sql("create table rename_table (id integer primary key)")
            .await;
        self.db
            .rename(&"rename_table".into(), Element::Table, "renamed_table")
            .await
            .unwrap();
        assert!(names(&self.tables().await).contains(&"renamed_table"));
        self.sql("create view rename_view as select id from renamed_table")
            .await;
        let renamed = self
            .db
            .rename(&"rename_view".into(), Element::View, "renamed_view")
            .await;
        assert_eq!(renamed.is_ok(), dialect != Dialect::Sqlite);
        let views = self.db.list_views(&self.default_schema()).await.unwrap();
        assert_eq!(
            names(&views).contains(&"renamed_view"),
            dialect != Dialect::Sqlite
        );
        self.sql(&format!("drop view {}", views[0].name)).await;
    }

    async fn people(&self, table: &str) -> Vec<Row> {
        self.rows(&format!("select * from {table} order by 1, 2"))
            .await
            .rows
    }

    async fn changes_rows(&self) {
        self.create_test_inserts().await;
        let person = |id: i64, first: &str, last: &str| {
            row([
                ("id", id.into()),
                ("first_name", first.into()),
                ("last_name", last.into()),
            ])
        };
        let changes = Changes {
            inserts: vec![
                insert("test_inserts", vec![person(1, "Tom", "Tester")]),
                insert(
                    "test_inserts",
                    vec![person(2, "Jane", "Doe"), person(3, "It's", "\\ \"")],
                ),
            ],
            updates: vec![update(
                "test_inserts",
                keys([("id", 1)]),
                "first_name",
                "Testy".into(),
            )],
            deletes: vec![delete("test_inserts", keys([("id", 2)]))],
        };
        let updated = self.db.apply_changes(&changes, None).await.unwrap();
        let first = [Value::Int(1), "Testy".into(), "Tester".into()];
        assert_eq!(updated.len(), 1);
        assert_eq!(updated[0].rows, std::slice::from_ref(&first));
        let third = [Value::Int(3), "It's".into(), "\\ \"".into()];
        assert_eq!(self.people("test_inserts").await, [first, third]);
        assert!(
            self.db
                .apply_changes(&Changes::default(), None)
                .await
                .unwrap()
                .is_empty()
        );
    }

    async fn undoes_failed_changes(&self) {
        if !self.transactions {
            return;
        }
        self.create_test_inserts().await;
        let person = |id: i64| row([("id", id.into()), ("first_name", "Terry".into())]);
        let twice = vec![insert("test_inserts", vec![person(1)]); 2];
        let changes = Changes {
            inserts: twice,
            ..Changes::default()
        };
        assert!(self.db.apply_changes(&changes, None).await.is_err());
        assert!(self.people("test_inserts").await.is_empty());
        let changes = Changes {
            inserts: vec![insert("test_inserts", vec![person(1)])],
            ..Changes::default()
        };
        self.db.apply_changes(&changes, None).await.unwrap();
        let changes = Changes {
            inserts: vec![insert("test_inserts", vec![person(2), person(3)])],
            updates: vec![update("test_inserts", keys([("id", 1)]), "id", 2.into())],
            deletes: vec![delete("test_inserts", keys([("id", 1)]))],
        };
        assert!(self.db.apply_changes(&changes, None).await.is_err());
        assert_eq!(
            self.people("test_inserts").await,
            [[1.into(), "Terry".into(), Value::Null]]
        );
    }

    async fn changes_rows_with_composite_key(&self) {
        let table = "test_inserts_composite_pk";
        self.sql(&format!(
            "create table {table} (id1 integer not null, id2 integer not null,
                first_name varchar(255), primary key (id1, id2))"
        ))
        .await;
        let person = |id1: i64, id2: i64, name: &str| {
            row([
                ("id1", id1.into()),
                ("id2", id2.into()),
                ("first_name", name.into()),
            ])
        };
        let changes = Changes {
            inserts: vec![
                insert(table, vec![person(1, 1, "Tom")]),
                insert(table, vec![person(1, 2, "Jane")]),
                insert(table, vec![person(2, 1, "John")]),
            ],
            updates: vec![
                update(
                    table,
                    keys([("id1", 1), ("id2", 1)]),
                    "first_name",
                    "Testy".into(),
                ),
                update(
                    table,
                    keys([("id1", 2), ("id2", 1)]),
                    "first_name",
                    "Tester".into(),
                ),
            ],
            deletes: vec![delete(table, keys([("id1", 1), ("id2", 2)]))],
        };
        assert_eq!(
            self.db.apply_changes(&changes, None).await.unwrap().len(),
            2
        );
        let expected = [
            [Value::Int(1), 1.into(), "Testy".into()],
            [Value::Int(2), 1.into(), "Tester".into()],
        ];
        assert_eq!(self.people(table).await, expected);
        if !self.transactions {
            return;
        }
        let changes = Changes {
            inserts: vec![insert(table, vec![person(3, 1, "Ann")])],
            updates: vec![update(
                table,
                keys([("id1", 1), ("id2", 1)]),
                "id1",
                2.into(),
            )],
            ..Changes::default()
        };
        assert!(self.db.apply_changes(&changes, None).await.is_err());
        assert_eq!(self.people(table).await, expected);
    }

    async fn writes_nulls_and_defaults(&self) {
        self.sql(
            "create table null_default_test (id integer not null primary key, nullable_col varchar(255),
                with_default varchar(255) default 'hello')",
        )
        .await;
        let changes = Changes {
            inserts: vec![insert(
                "null_default_test",
                vec![row([("id", 1.into()), ("nullable_col", Value::Null)])],
            )],
            ..Changes::default()
        };
        self.db.apply_changes(&changes, None).await.unwrap();
        let rows = self.people("null_default_test").await;
        assert_eq!(rows, [[1.into(), Value::Null, "hello".into()]]);
    }

    async fn sets_description(&self) {
        let table = TableRef::from("group_table");
        let result = self.db.set_description(&table, "it's a \"test\"").await;
        assert_eq!(result.is_ok(), self.db.features().comments);
        if self.db.features().comments {
            let properties = self.db.table_properties(&table).await.unwrap();
            assert_eq!(properties.description.unwrap(), "it's a \"test\"");
        }
    }

    async fn alters_relations(&self) {
        self.sql(
            "create table rel_parent (id integer not null primary key);
            create table rel_child (id integer not null primary key, parent_ref integer not null)",
        )
        .await;
        let mut spec = AlterRelations {
            table: "rel_child".into(),
            adds: vec![NewRelation {
                name: Some("rel_child_fk".into()),
                from_column: "parent_ref".into(),
                to: "rel_parent".into(),
                to_column: "id".into(),
                on_update: None,
                on_delete: Some("CASCADE".into()),
            }],
            drops: Vec::new(),
        };
        if self.dialect() == Dialect::Sqlite {
            assert!(matches!(
                self.db.alter_relations(&spec).await,
                Err(Error::NotSupported)
            ));
            return;
        }
        self.db.alter_relations(&spec).await.unwrap();
        if !self.transactions {
            return;
        }
        let keys = self.db.outgoing_keys(&spec.table).await.unwrap();
        assert_eq!((keys.len(), keys[0].name.as_str()), (1, "rel_child_fk"));
        assert_eq!(keys[0].on_delete.as_deref(), Some("CASCADE"));
        spec.adds.clear();
        spec.drops = vec!["rel_child_fk".into()];
        self.db.alter_relations(&spec).await.unwrap();
        assert!(self.db.outgoing_keys(&spec.table).await.unwrap().is_empty());
    }

    async fn cancels_query(&self) {
        let start = Instant::now();
        let options = QueryOptions::default();
        let cancel = options.cancel.clone();
        let query = self.db.query(self.slow_query, &options);
        let stop = async {
            tokio::time::sleep(Duration::from_millis(250)).await;
            cancel.cancel();
        };
        let (result, ()) = tokio::join!(query, stop);
        assert!(matches!(result, Err(Error::Canceled)), "{result:?}");
        assert!(start.elapsed() < Duration::from_secs(3));
        assert_eq!(self.number("select 1").await, 1);
        // Canceled before it starts.
        let result = self.db.query("delete from test_param", &options).await;
        assert!(matches!(result, Err(Error::Canceled)), "{result:?}");
        assert_eq!(self.number("select count(*) from test_param").await, 5);
    }

    async fn writes_change_sql(&self) {
        let id = Value::Bytes(vec![0xde, 0xad, 0xbe, 0xef]);
        let keys = vec![("id".to_string(), id.clone())];
        let changes = Changes {
            inserts: vec![insert(
                "test_inserts",
                vec![row([("id", id), ("name", "beef".into())])],
            )],
            updates: vec![update("test_inserts", keys.clone(), "name", "beefy".into())],
            deletes: vec![delete("test_inserts", keys)],
        };
        let q = |name| self.dialect().quote(name);
        let table = match self.db.default_schema() {
            Some(schema) => format!("{}.{}", q(schema), q("test_inserts")),
            None => q("test_inserts"),
        };
        let (id, name) = (q("id"), q("name"));
        let bytes = match self.dialect() {
            Dialect::Postgres => "'\\xdeadbeef'",
            _ => "X'deadbeef'",
        };
        let sql = self.db.changes_sql(&changes).await.unwrap().unwrap();
        assert_eq!(
            sql,
            format!(
                "insert into {table} ({id}, {name}) values ({bytes}, 'beef');\
                update {table} set {name} = 'beefy' where {id} = {bytes};\
                delete from {table} where {id} = {bytes};"
            )
        );
    }

    async fn writes_select_sql(&self) {
        let query = TableQuery {
            table: "jobs".into(),
            filter: Filter::Conditions(vec![condition("hourly_rate", Operator::IsNull, &[])]),
            limit: Some(100),
            offset: Some(0),
            ..TableQuery::default()
        };
        let sql = self.db.select_sql(&query).unwrap();
        let q = |name| self.dialect().quote(name);
        let schema = self
            .db
            .default_schema()
            .map(|schema| q(schema) + ".")
            .unwrap_or_default();
        assert_eq!(
            sql,
            format!(
                "SELECT * FROM {schema}{} WHERE {} IS NULL LIMIT 100 OFFSET 0",
                q("jobs"),
                q("hourly_rate")
            )
        );
        self.sql(&sql).await;
    }

    async fn creates_table(&self) {
        let column = |name: &str, data_type: &str| NewColumn {
            name: name.into(),
            data_type: data_type.into(),
            ..NewColumn::default()
        };
        let mut columns = [
            column("id", "autoincrement"),
            column("name", "varchar(255)"),
        ];
        columns[0].primary_key = true;
        columns[1].default = Some("'x'".into());
        self.db
            .create_table(&"created_table".into(), &columns)
            .await
            .unwrap();
        let q = self.dialect().quote("created_table");
        self.sql(&format!("insert into {q} (name) values ('a'), ('b')"))
            .await;
        let rows = self.people("created_table").await;
        assert_eq!(
            rows,
            [[Value::Int(1), "a".into()], [Value::Int(2), "b".into()]]
        );
        let keys = self.db.primary_keys(&"created_table".into()).await.unwrap();
        assert_eq!(keys[0].name, "id");
    }

    async fn handles_binary(&self) {
        let bytes = |bytes: &[u8]| Value::Bytes(bytes.into());
        let line = |id: i64, bin| row([("id", id.into()), ("bin", bin)]);
        let changes = Changes {
            inserts: vec![insert(
                "contains_binary",
                vec![
                    line(1, Value::Null),
                    line(2, bytes(&[])),
                    line(3, bytes(&[0])),
                    line(4, bytes(b"\xff'\\")),
                ],
            )],
            ..Changes::default()
        };
        self.db.apply_changes(&changes, None).await.unwrap();
        let query = || TableQuery {
            order: order("id", Direction::Asc),
            ..TableQuery::default()
        };
        let rows = self.select("contains_binary", query()).await;
        let expected = [Value::Null, bytes(&[]), bytes(&[0]), bytes(b"\xff'\\")];
        assert_eq!(rows.column("bin"), expected.iter().collect::<Vec<_>>());
        assert_eq!(
            rows.fields
                .iter()
                .map(|field| field.binary)
                .collect::<Vec<_>>(),
            [false, true]
        );
        let columns = self.columns("contains_binary").await;
        assert_eq!(
            columns
                .iter()
                .map(|column| column.binary)
                .collect::<Vec<_>>(),
            [false, true]
        );
        let key = keys([("id", 4)]);
        let changes = Changes {
            updates: vec![update("contains_binary", key, "bin", bytes(b"\xee\xff"))],
            ..Changes::default()
        };
        let updated = self.db.apply_changes(&changes, None).await.unwrap();
        assert_eq!(updated[0].get(0, "bin"), Some(&bytes(b"\xee\xff")));
    }

    async fn runs_streamed_query_once(&self) {
        self.sql("create table counted (note varchar(50), value integer)")
            .await;
        let add = "insert into counted (note, value) values ('hello', 42)";
        let sql = match self.dialect() {
            Dialect::Postgres => format!("with ins as ({add} returning *) select * from ins"),
            Dialect::Mysql => format!("{add}; select * from counted"),
            Dialect::Sqlite => format!("{add} returning *"),
        };
        let mut stream = self.db.stream(&sql, 100).await.unwrap();
        assert_eq!(stream.fields.len(), 2);
        assert_eq!(
            stream.next().await.unwrap().unwrap(),
            [["hello".into(), Value::Int(42)]]
        );
        assert!(stream.next().await.is_none());
        assert_eq!(self.number("select count(*) from counted").await, 1);
    }

    async fn replaces_params(&self) {
        let sql = "select * from test_param where id = ? and data = ? and is_draft = ?";
        let params = statement::Params::Positional(&["5", "'Neo'", "0"]);
        let rows = self
            .rows(&statement::replace_params(self.dialect(), sql, &params))
            .await;
        assert_eq!(rows.rows, [[5.into(), "Neo".into(), Value::Int(0)]]);
        for marks in [
            [":a", ":b", ":c"],
            ["$1", "$2", "$3"],
            ["@a", "@b", "@c"],
            ["?1", "?2", "?3"],
        ] {
            let [a, b, c] = marks;
            let sql = format!(
                "select * from test_param where id = {a} and data = {b} and is_draft = {c}"
            );
            let values = std::iter::zip(marks, ["5", "'Neo'", "0"]).collect();
            let sql =
                statement::replace_params(self.dialect(), &sql, &statement::Params::Named(values));
            assert_eq!(self.rows(&sql).await.rows.len(), 1, "{sql}");
        }
    }

    async fn reports_error_position(&self) {
        let sql = "select 'é'; select missing_column from test_param";
        let error = self
            .db
            .query(sql, &QueryOptions::default())
            .await
            .unwrap_err();
        let Error::Database { position, code, .. } = &error else {
            panic!("{error:?}");
        };
        assert!(error.to_string().contains("missing_column"));
        assert!(code.is_some());
        if self.dialect() != Dialect::Mysql {
            assert_eq!(*position, Some(20));
        }
    }

    async fn create_commit_table(&self) {
        self.sql(
            "drop table if exists manual_commit_test;
            create table manual_commit_test (id integer not null primary key, name varchar(255))",
        )
        .await;
    }

    async fn committed(&self) -> i64 {
        self.number("select count(*) from manual_commit_test").await
    }

    async fn in_tab(&self, tab: TabId, sql: &str) -> Vec<QueryResult> {
        let options = QueryOptions {
            tab: Some(tab),
            ..QueryOptions::default()
        };
        self.db.query(sql, &options).await.unwrap()
    }

    async fn isolates_transactions(&self) {
        if !self.db.features().transactions {
            assert!(matches!(self.db.reserve(1).await, Err(Error::NotSupported)));
            return;
        }
        if !self.transactions {
            return;
        }
        self.create_commit_table().await;
        let db = &self.db;
        assert!(matches!(db.begin(1).await, Err(Error::NotReserved)));
        db.reserve(1).await.unwrap();
        assert!(matches!(db.reserve(1).await, Err(Error::AlreadyReserved)));
        db.reserve(2).await.unwrap();
        assert!(matches!(db.reserve(3).await, Err(Error::MaxReserved)));
        db.begin(1).await.unwrap();
        db.begin(2).await.unwrap();
        self.in_tab(1, "insert into manual_commit_test values (1, 'a')")
            .await;
        self.in_tab(2, "insert into manual_commit_test values (2, 'b')")
            .await;
        assert_eq!(self.committed().await, 0);
        let own = self.in_tab(1, "select * from manual_commit_test").await;
        assert_eq!(own[0].data.rows.len(), 1);
        db.commit(1).await.unwrap();
        assert_eq!(self.committed().await, 1);
        db.rollback(2).await.unwrap();
        assert_eq!(self.committed().await, 1);
        // Releasing a connection rolls back what is not committed.
        db.begin(1).await.unwrap();
        self.in_tab(1, "delete from manual_commit_test").await;
        db.release(1).await.unwrap();
        db.release(2).await.unwrap();
        db.release(2).await.unwrap();
        assert_eq!(self.committed().await, 1);
        // An unfinished transaction does not stay on a shared connection.
        self.sql("begin; insert into manual_commit_test values (9, 'x')")
            .await;
        assert_eq!(self.committed().await, 1);
        self.create_commit_table().await;
    }

    async fn applies_changes_in_transactions(&self) {
        if !self.db.features().transactions || !self.transactions {
            return;
        }
        self.create_commit_table().await;
        self.sql("insert into manual_commit_test values (1, 'a'), (2, 'b')")
            .await;
        let table = "manual_commit_test";
        let changes = Changes {
            inserts: vec![insert(
                table,
                vec![row([("id", 3.into()), ("name", "c".into())])],
            )],
            updates: vec![update(table, keys([("id", 1)]), "name", "new".into())],
            deletes: vec![delete(table, keys([("id", 2)]))],
        };
        for commit in [false, true] {
            self.db.reserve(1).await.unwrap();
            self.db.begin(1).await.unwrap();
            self.db.apply_changes(&changes, Some(1)).await.unwrap();
            self.in_tab(1, "insert into manual_commit_test values (4, 'd')")
                .await;
            let before = self.people(table).await;
            assert_eq!(
                before,
                [[Value::Int(1), "a".into()], [Value::Int(2), "b".into()]]
            );
            match commit {
                true => self.db.commit(1).await.unwrap(),
                false => self.db.rollback(1).await.unwrap(),
            }
            self.db.release(1).await.unwrap();
        }
        let rows = self
            .rows("select name from manual_commit_test order by id")
            .await;
        assert_eq!(texts(&rows, "name"), ["new", "c", "d"]);
    }

    async fn refuses_writes_on_request(&self) {
        let options = QueryOptions {
            read_only: true,
            ..QueryOptions::default()
        };
        for sql in ["delete from test_param", "select 1; delete from test_param"] {
            let result = self.db.query(sql, &options).await;
            assert!(matches!(result, Err(Error::ReadOnly)));
        }
        let rows = self
            .db
            .query("select * from test_param", &options)
            .await
            .unwrap();
        assert_eq!(rows[0].data.rows.len(), 5);
    }

    /// What a read-only connection has to allow and refuse.
    pub async fn run_read_only(&self, report: &mut Report) {
        cases!(
            report,
            self,
            lists_tables,
            lists_indexes,
            lists_columns,
            reads_properties,
            finds_primary_keys,
            selects_columns,
            refuses_writes_on_request,
            refuses_all_writes,
        );
    }

    async fn refuses_all_writes(&self) {
        let db = &self.db;
        let table = TableRef::from("group_table");
        let before = self.tables().await;
        let changes = Changes {
            deletes: vec![delete("test_param", keys([("id", 1)]))],
            ..Changes::default()
        };
        let column = NewColumn {
            name: "a".into(),
            data_type: "integer".into(),
            ..NewColumn::default()
        };
        let alter = AlterTable {
            table: table.clone(),
            drops: vec!["select_col".into()],
            ..AlterTable::default()
        };
        let raw = TableQuery {
            table: table.clone(),
            filter: Filter::Sql("1 = 1; delete from test_param".into()),
            ..TableQuery::default()
        };
        let mut results = vec![
            (
                "query",
                db.query("delete from test_param", &QueryOptions::default())
                    .await
                    .map(drop),
            ),
            ("select", db.select(&raw).await.map(drop)),
            (
                "stream",
                db.stream("delete from test_param", 10).await.map(drop),
            ),
            ("changes", db.apply_changes(&changes, None).await.map(drop)),
            ("create", db.create_table(&"nope".into(), &[column]).await),
            ("alter", db.alter_table(&alter).await),
            ("rename", db.rename(&table, Element::Table, "nope").await),
            ("drop", db.drop_element(&table, Element::Table).await),
            ("truncate", db.truncate(&table).await),
            ("truncate all", db.truncate_all(None).await),
            ("duplicate", db.duplicate(&table, "nope").await),
            (
                "create database",
                db.create_database("nope", "utf8", "utf8_general_ci")
                    .await
                    .map(drop),
            ),
        ];
        if db.features().comments {
            results.push(("describe", db.set_description(&table, "nope").await));
        }
        for (name, result) in results {
            assert!(matches!(result, Err(Error::ReadOnly)), "{name}: {result:?}");
        }
        assert_eq!(self.tables().await, before);
        assert_eq!(self.number("select count(*) from test_param").await, 5);
    }
}

//! Needs the servers of `tests/databases.sh`.

#[macro_use]
mod common;

use common::{Report, Suite, insert, keys, row, texts, update};
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_db::*;

fn connection(port: u16, database: &str) -> SavedConnection {
    let mut connection = SavedConnection::new(ConnectionKind::Postgres);
    connection.host = Some("127.0.0.1".into());
    connection.port = Some(port);
    connection.username = Some("postgres".into());
    connection.password = Some("example".into());
    connection.database = Some(database.into());
    connection
}

async fn open(connection: &SavedConnection) -> Suite {
    let db = connect(connection, &Limits::default()).await.unwrap();
    Suite {
        generated_columns: version(&*db) >= 12,
        db,
        transactions: true,
        slow_query: "select pg_sleep(5)",
    }
}

fn version(db: &dyn Driver) -> u32 {
    let version = db.version().strip_prefix("PostgreSQL ").unwrap();
    version.split('.').next().unwrap().parse().unwrap()
}

/// Makes a new database, so that tests can run at the same time and again.
async fn create(port: u16, name: &str) -> SavedConnection {
    let suite = open(&connection(port, "postgres")).await;
    suite.sql(&format!("drop database if exists {name}")).await;
    suite.db.create_database(name, "UTF8", "").await.unwrap();
    connection(port, name)
}

async fn run_all(port: u16) {
    let suite = open(&create(port, "banana").await).await;
    suite.set_up().await;
    let mut report = Report::default();
    suite.run_common(&mut report).await;
    let suite = Postgres(suite);
    cases!(
        report,
        suite,
        saves_arrays,
        writes_table_scripts,
        keeps_intervals,
        lists_partitions,
        separates_schemas,
        inherits,
        inserts_question_marks,
        names_types,
        filters_keys_by_schema,
        drops_schema,
        reads_enums,
        reads_expression_indexes,
        reads_comments,
        reads_foreign_key_actions,
        separates_routines,
        reads_materialized_views,
        decodes_values,
        recovers_after_errors,
        stops_unread_stream,
        stops_dropped_query,
        truncates_all,
    );
    report.finish(&format!("PostgreSQL on port {port}"));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn postgres16() {
    run_all(55416).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn postgres94() {
    run_all(55494).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn postgres93() {
    run_all(55493).await;
}

async fn run_read_only(port: u16) {
    let mut connection = create(port, "read_only").await;
    open(&connection).await.set_up().await;
    connection.read_only = true;
    let mut report = Report::default();
    open(&connection).await.run_read_only(&mut report).await;
    report.finish(&format!("Read-only PostgreSQL on port {port}"));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn read_only16() {
    run_read_only(55416).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn read_only94() {
    run_read_only(55494).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn read_only93() {
    run_read_only(55493).await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn socket() {
    let folder = tempfile::tempdir_in("/tmp").unwrap();
    common::socket(folder.path().join(".s.PGSQL.5433"), 55416);
    let mut connection = connection(5433, "postgres");
    connection.host = Some("notarealhost".into());
    connection.use_socket = true;
    connection.socket_path = folder.path().to_str().map(Into::into);
    let rows = open(&connection).await.rows("SELECT 1 AS a").await;
    assert_eq!(rows.get(0, "a"), Some(&Value::Int(1)));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a server"]
async fn encrypts() {
    let mut connection = connection(55416, "postgres");
    let encrypted = "select ssl from pg_stat_ssl where pid = pg_backend_pid()";
    let suite = open(&connection).await;
    assert_eq!(suite.rows(encrypted).await.rows, [[Value::Bool(false)]]);
    connection.ssl = true;
    let suite = open(&connection).await;
    assert_eq!(suite.rows(encrypted).await.rows, [[Value::Bool(true)]]);
    // Canceling opens a second connection, which is encrypted too.
    let options = QueryOptions::default();
    let query = suite.db.query("select pg_sleep(5)", &options);
    let stop = async {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        options.cancel.cancel();
    };
    let (result, ()) = tokio::join!(query, stop);
    assert!(matches!(result, Err(Error::Canceled)));

    // The server's certificate, from its own files.
    let sql = "select pg_read_file('/etc/ssl/certs/ssl-cert-snakeoil.pem') as pem";
    let pem = texts(&suite.rows(sql).await, "pem").remove(0);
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
    let mut wrong = connection(55416, "postgres");
    wrong.password = Some("wrong".into());
    assert_eq!(
        failed(&wrong).await,
        "Database Connection Error: password authentication failed for user \"postgres\""
    );
    let missing = failed(&connection(55416, "missing")).await;
    assert_eq!(
        missing,
        "Database Connection Error: database \"missing\" does not exist"
    );
    let refused = failed(&connection(1, "postgres")).await;
    assert!(refused.contains("refused"), "{refused}");
}

struct Postgres(Suite);

impl Postgres {
    async fn save(&self, changes: Changes) -> Vec<Rows> {
        self.0.db.apply_changes(&changes, None).await.unwrap()
    }

    async fn tables(&self, schema: &str) -> Vec<Table> {
        self.0
            .db
            .list_tables(&NameFilter::name(schema))
            .await
            .unwrap()
    }

    async fn saves_arrays(&self) {
        self.0
            .sql(
                "create table witharrays (id integer primary key, names text[], normal text);
                insert into witharrays values (1, '{a,b,c}', 'foo');
                create type this_is_a_mood as enum ('sad', 'ok', 'happy');
                create table moody_people (id serial not null, current_mood this_is_a_mood default 'sad');
                create table extra_moody_people (id serial not null primary key,
                    current_moods this_is_a_mood[] default '{sad, happy}');
                insert into extra_moody_people values (1, '{sad,happy}')",
            )
            .await;
        let list = |items: &[&str]| Value::Array(items.iter().map(|item| (*item).into()).collect());
        for (value, expected) in [
            ("[]".into(), list(&[])),
            (list(&["x", "y \"z\""]), list(&["x", "y \"z\""])),
            (r#"["x", "y", "z"]"#.into(), list(&["x", "y", "z"])),
            ("{x,y}".into(), list(&["x", "y"])),
        ] {
            let key = || keys([("id", 1)]);
            let updates = vec![
                update("witharrays", key(), "names", value),
                update("witharrays", key(), "normal", "Bananas".into()),
            ];
            let saved = self
                .save(Changes {
                    updates,
                    ..Changes::default()
                })
                .await;
            assert_eq!(saved[1].rows, [[Value::Int(1), expected, "Bananas".into()]]);
        }
        let new = row([
            ("names", list(&[])),
            ("id", 2.into()),
            ("normal", "xyz".into()),
        ]);
        self.save(Changes {
            inserts: vec![insert("witharrays", vec![new])],
            ..Changes::default()
        })
        .await;
        let updates = vec![update(
            "extra_moody_people",
            keys([("id", 1)]),
            "current_moods",
            "{happy,ok}".into(),
        )];
        let saved = self
            .save(Changes {
                updates,
                ..Changes::default()
            })
            .await;
        assert_eq!(
            saved[0].get(0, "current_moods"),
            Some(&list(&["happy", "ok"]))
        );
    }

    async fn writes_table_scripts(&self) {
        self.0
            .sql(
                "create table test_pk_script (first_key varchar(255) not null,
                    second_key varchar(255) not null, primary key (first_key, second_key))",
            )
            .await;
        let script = async |table: &str| self.0.db.table_script(&table.into()).await.unwrap();
        assert_eq!(
            script("test_pk_script").await,
            "CREATE TABLE public.test_pk_script (\n  first_key character varying(255) NOT NULL,\n  \
             second_key character varying(255) NOT NULL\n);\n\n\
             ALTER TABLE public.test_pk_script ADD CONSTRAINT test_pk_script_pkey PRIMARY KEY (first_key, second_key)"
        );
        assert_eq!(
            script("moody_people").await,
            "CREATE TABLE public.moody_people (\n  id serial NOT NULL,\n  \
             current_mood this_is_a_mood NULL DEFAULT 'sad'::this_is_a_mood\n);\n"
        );
        // Every script has to run again.
        let mut tables = vec!["people", "MixedCase", "test_param", "tablewith'char"];
        if self.0.generated_columns {
            self.0
                .sql("create table with_identity (id bigint generated always as identity)")
                .await;
            tables.extend(["with_generated_cols", "with_identity"]);
        }
        for table in tables {
            let sql = script(table).await;
            self.0.sql(&format!("create schema copy; begin; set local search_path to copy; {}; commit; drop schema copy cascade",
                sql.replace("public.", "copy."))).await;
        }
        assert!(self.0.db.table_script(&"missing".into()).await.is_err());
    }

    async fn keeps_intervals(&self) {
        self.0.sql("create table test_intervals (id integer primary key, amount_of_time interval); insert into test_intervals values (1, '00:15:00')").await;
        let rows = self.0.select("test_intervals", TableQuery::default()).await;
        assert_eq!(rows.rows, [[Value::Int(1), "00:15:00".into()]]);
    }

    async fn lists_partitions(&self) {
        let table = TableRef::from("partitionedtable");
        if !self.0.db.features().partitions {
            assert!(self.0.db.list_partitions(&table).await.unwrap().is_empty());
            return;
        }
        self.0.sql(
            "create table partitionedtable (recordid serial, number int) partition by range (number);
            create table partition_1 partition of partitionedtable for values from (0) to (10);
            create table party partition of partitionedtable for values from (21) to (30)").await;
        let partitions = self.0.db.list_partitions(&table).await.unwrap();
        assert_eq!(
            (partitions.len(), partitions[0].name.as_str()),
            (2, "partition_1")
        );
        assert_eq!(partitions[0].expression, "FOR VALUES FROM (0) TO (10)");
        let tables = self.tables("public").await;
        let find = |name| tables.iter().find(|table| table.name == name).unwrap();
        assert!(find("partitionedtable").partitioned && !find("partitionedtable").is_partition);
        assert!(find("partition_1").is_partition && find("party").is_partition);
        let spec = AlterPartitions {
            table,
            adds: vec![("added".into(), "FOR VALUES FROM (40) TO (50)".into())],
            changes: vec![("party".into(), "FOR VALUES FROM (20) TO (30)".into())],
            detaches: vec!["partition_1".into()],
        };
        self.0.db.alter_partitions(&spec).await.unwrap();
        let partitions = self.0.db.list_partitions(&spec.table).await.unwrap();
        let expressions = partitions
            .iter()
            .map(|partition| partition.expression.as_str());
        assert_eq!(
            expressions.collect::<Vec<_>>(),
            [
                "FOR VALUES FROM (40) TO (50)",
                "FOR VALUES FROM (20) TO (30)"
            ]
        );
    }

    async fn separates_schemas(&self) {
        self.0.sql(
            "create schema schema1; create table schema1.duptable (id integer primary key);
            create schema schema2; create table schema2.duptable (id integer primary key);
            create schema \"1234\"; create table \"1234\".\"5678\" (id serial primary key, \"9101\" integer)").await;
        let tables = self.0.db.list_tables(&NameFilter::default()).await.unwrap();
        for schema in ["schema1", "schema2"] {
            let same = tables
                .iter()
                .filter(|table| table.schema.as_deref() == Some(schema));
            assert_eq!(same.count(), 1);
        }
        assert_eq!(self.tables("1234").await[0].name, "5678");
        let table = TableRef::new(Some("1234"), "5678");
        let columns = self.0.db.list_columns(Some(&table)).await.unwrap();
        assert_eq!(columns[1].name, "9101");
    }

    async fn inherits(&self) {
        self.0
            .sql(
                "create table parent (id integer primary key); create table parent2 (id2 integer);
            create table child (name varchar(100)) inherits (parent, parent2)",
            )
            .await;
        assert!(
            self.0
                .db
                .list_partitions(&"parent".into())
                .await
                .unwrap()
                .is_empty()
        );
        let tables = self.tables("public").await;
        let children = tables
            .iter()
            .filter(|table| table.name == "child")
            .collect::<Vec<_>>();
        assert_eq!((children.len(), children[0].is_partition), (1, false));
    }

    async fn inserts_question_marks(&self) {
        self.0
            .sql(
                "create table withquestionmark (\"approved?\" boolean default false,
            str_col varchar(255) not null, another_str_col varchar(255) not null primary key)",
            )
            .await;
        let new = row([
            ("str_col", "hello?".into()),
            ("another_str_col", "???".into()),
            ("approved?", true.into()),
        ]);
        self.save(Changes {
            inserts: vec![insert("withquestionmark", vec![new])],
            ..Changes::default()
        })
        .await;
        let rows = self
            .0
            .select("withquestionmark", TableQuery::default())
            .await;
        assert_eq!(
            rows.rows,
            [[Value::Bool(true), "hello?".into(), "???".into()]]
        );
    }

    async fn names_types(&self) {
        self.0
            .sql(
                "create table various_types (id integer primary key, amount double precision,
            price numeric(8, 2), at timestamp(3), code char(3))",
            )
            .await;
        let columns = self.0.columns("various_types").await;
        let types = columns.iter().map(|column| column.data_type.as_str());
        assert_eq!(
            types.collect::<Vec<_>>(),
            [
                "int4(32,0)",
                "float8(53)",
                "numeric(8,2)",
                "timestamp(3)",
                "bpchar(3)"
            ]
        );
    }

    async fn filters_keys_by_schema(&self) {
        for schema in ["schema_test_1", "schema_test_2"] {
            self.0
                .sql(&format!(
                    "create schema {schema};
                create table {schema}.parent (id integer primary key, name varchar(100));
                create table {schema}.child (id integer primary key,
                    parent_id integer references {schema}.parent (id))"
                ))
                .await;
        }
        for schema in ["schema_test_1", "schema_test_2"] {
            let [parent, child] = ["parent", "child"].map(|name| TableRef::new(Some(schema), name));
            let keys = self.0.db.outgoing_keys(&child).await.unwrap();
            assert_eq!(keys.len(), 1);
            assert_eq!((&keys[0].from, &keys[0].to), (&child, &parent));
            assert_eq!(self.0.db.incoming_keys(&parent).await.unwrap(), keys);
        }
    }

    async fn drops_schema(&self) {
        self.0.sql("create schema test_schema_drop").await;
        let schemas = async || {
            self.0
                .db
                .list_schemas(&NameFilter::default())
                .await
                .unwrap()
        };
        assert!(schemas().await.contains(&"test_schema_drop".into()));
        self.0
            .db
            .drop_element(&"test_schema_drop".into(), Element::Schema)
            .await
            .unwrap();
        assert!(!schemas().await.contains(&"test_schema_drop".into()));
    }

    async fn reads_enums(&self) {
        let column = async |table: &str, at: usize| self.0.columns(table).await.remove(at);
        let mood = column("moody_people", 1).await;
        assert_eq!(mood.enum_values.unwrap(), ["sad", "ok", "happy"]);
        assert!(!mood.is_array);
        for column in [
            column("witharrays", 1).await,
            column("extra_moody_people", 1).await,
        ] {
            assert!(column.is_array && column.enum_values.is_none());
        }
    }

    async fn reads_expression_indexes(&self) {
        self.0.sql(
            "create table test_indexes (first_name text not null, last_name text not null);
            create index single_column on test_indexes (first_name);
            create index multi_column on test_indexes (first_name, last_name desc);
            create index single_expression on test_indexes (lower(first_name));
            create index multi_expression on test_indexes (lower(first_name), lower(last_name));
            create index expression_with_comma on test_indexes ((lower(first_name) || ', ' || lower(last_name)));
            create index expression_with_double_quote on test_indexes (('\"' || first_name))").await;
        let indexes = self
            .0
            .db
            .list_indexes(&"test_indexes".into())
            .await
            .unwrap();
        let counts = indexes
            .iter()
            .map(|index| (index.name.as_str(), index.columns.len()));
        assert_eq!(
            counts.collect::<Vec<_>>(),
            [
                ("single_column", 1),
                ("multi_column", 2),
                ("single_expression", 1),
                ("multi_expression", 2),
                ("expression_with_comma", 1),
                ("expression_with_double_quote", 1)
            ]
        );
        assert_eq!(indexes[1].columns[1].direction, Direction::Desc);
        assert_eq!(indexes[2].columns[0].name, "lower(first_name)");
        if self.0.db.features().nulls_not_distinct {
            self.0
                .sql("create table has_indexes_2 (text varchar(255) unique nulls not distinct)")
                .await;
            let indexes = self
                .0
                .db
                .list_indexes(&"has_indexes_2".into())
                .await
                .unwrap();
            assert!(indexes[0].nulls_not_distinct);
        }
    }

    async fn reads_comments(&self) {
        self.0
            .sql(
                "create table comment_test (id integer primary key, name varchar(255));
            comment on column comment_test.name is 'Name of the person'",
            )
            .await;
        let columns = self.0.columns("comment_test").await;
        let comments = columns.iter().map(|column| column.comment.as_deref());
        assert_eq!(
            comments.collect::<Vec<_>>(),
            [None, Some("Name of the person")]
        );
    }

    async fn reads_foreign_key_actions(&self) {
        self.0.sql(
            "create table departments (dept_code varchar(10), location_id integer, primary key (dept_code, location_id));
            create table managers (manager_id serial primary key);
            create table employees (emp_id serial primary key, dept_code varchar(10), location_id integer, manager_id integer,
                constraint fk_emp_dept foreign key (dept_code, location_id)
                    references departments (dept_code, location_id) on update cascade on delete cascade,
                constraint fk_emp_manager foreign key (manager_id)
                    references managers (manager_id) on update set null on delete restrict);
            create table categories (cat_id serial primary key, parent_cat_id integer,
                constraint fk_cat_parent foreign key (parent_cat_id)
                    references categories (cat_id) on update no action on delete set default)").await;
        let describe = |key: &ForeignKey| {
            let actions = [&key.on_update, &key.on_delete].map(|action| action.clone().unwrap());
            (
                key.name.clone(),
                key.from_columns.join("+"),
                key.to.name.clone(),
                key.to_columns.join("+"),
                actions.join("/"),
            )
        };
        let keys = async |table: &str| {
            let keys = self.0.db.outgoing_keys(&table.into()).await.unwrap();
            keys.iter().map(describe).collect::<Vec<_>>()
        };
        let expected = |name: &str, from: &str, to: &str, columns: &str, actions: &str| {
            (
                name.to_string(),
                from.to_string(),
                to.to_string(),
                columns.to_string(),
                actions.to_string(),
            )
        };
        assert_eq!(
            keys("employees").await,
            [
                expected(
                    "fk_emp_dept",
                    "dept_code+location_id",
                    "departments",
                    "dept_code+location_id",
                    "CASCADE/CASCADE"
                ),
                expected(
                    "fk_emp_manager",
                    "manager_id",
                    "managers",
                    "manager_id",
                    "SET NULL/RESTRICT"
                ),
            ]
        );
        assert_eq!(
            keys("categories").await,
            [expected(
                "fk_cat_parent",
                "parent_cat_id",
                "categories",
                "cat_id",
                "NO ACTION/SET DEFAULT"
            )]
        );
        let properties = self
            .0
            .db
            .table_properties(&"categories".into())
            .await
            .unwrap();
        assert_eq!(
            (properties.relations.len(), properties.owner.as_deref()),
            (1, Some("postgres"))
        );
        assert!(properties.index_size > 0);
    }

    async fn separates_routines(&self) {
        self.0.sql(
            "create function overload_test(integer) returns integer language sql immutable as 'SELECT $1::integer + 1';
            create function overload_test(name text) returns text language sql immutable as 'SELECT $1::text || ''!'''").await;
        let mut routines = self
            .0
            .db
            .list_routines(&NameFilter::name("public"))
            .await
            .unwrap();
        routines.retain(|routine| routine.name == "overload_test");
        assert_eq!(routines.len(), 2);
        assert_ne!(routines[0].id, routines[1].id);
        for routine in &routines {
            let params = routine.params.as_ref().unwrap();
            let returns = routine.return_type.as_deref().unwrap();
            assert_eq!(
                params[0].name,
                if returns == "text" { "name" } else { "arg1" }
            );
            assert_eq!(params[0].data_type, returns);
            let script = self.0.db.routine_script(routine).await.unwrap();
            assert!(script.contains(&format!("RETURNS {returns}")), "{script}");
        }
    }

    async fn reads_materialized_views(&self) {
        self.0
            .sql("create materialized view mat as select id, data from test_param")
            .await;
        let views = self
            .0
            .db
            .list_views(&NameFilter::name("public"))
            .await
            .unwrap();
        let view = views.iter().find(|view| view.name == "mat").unwrap();
        assert_eq!(view.kind, TableKind::MaterializedView);
        let columns = self.0.columns("mat").await;
        assert_eq!(
            (columns.len(), columns[1].data_type.as_str()),
            (2, "character varying(255)")
        );
        let all = self.0.db.list_columns(None).await.unwrap();
        assert_eq!(all.iter().filter(|column| column.table == "mat").count(), 2);
        let script = self
            .0
            .db
            .view_script(&view.table_ref(), view.kind)
            .await
            .unwrap();
        self.0
            .db
            .drop_element(&view.table_ref(), Element::MaterializedView)
            .await
            .unwrap();
        self.0.sql(&script).await;
        self.0
            .db
            .drop_element(&view.table_ref(), Element::MaterializedView)
            .await
            .unwrap();
    }

    async fn decodes_values(&self) {
        let sql = "select true as a, 1.50::numeric as b, 0.1::float8 as c, '{\"a\": [1.10]}'::json as d,
            array[1, null] as e, '2020-01-02 03:04:05'::timestamp as f, null::int as g, point(1, 2) as h,
            'x'::name as i, 'NaN'::float4 = 'NaN'::float4 as j, 9223372036854775807 as k";
        let result = self.0.rows(sql).await;
        let json = serde_json::from_str::<serde_json::Value>("{\"a\": [1.10]}").unwrap();
        assert_eq!(
            result.rows[0],
            [
                Value::Bool(true),
                Value::Decimal("1.50".into()),
                Value::Float(0.1),
                Value::Json(json),
                Value::Array(vec![1.into(), Value::Null]),
                "2020-01-02 03:04:05".into(),
                Value::Null,
                "(1,2)".into(),
                "x".into(),
                Value::Bool(true),
                Value::Int(i64::MAX),
            ]
        );
        let types = result
            .fields
            .iter()
            .map(|field| field.data_type.as_deref().unwrap());
        assert_eq!(
            types.collect::<Vec<_>>(),
            [
                "bool",
                "numeric",
                "float8",
                "json",
                "_int4",
                "timestamp",
                "int4",
                "point",
                "name",
                "bool",
                "int8"
            ]
        );
        let rows = self.0.rows("select current_mood from moody_people").await;
        assert_eq!(rows.fields[0].data_type.as_deref(), Some("this_is_a_mood"));
        // A script may use what it has just created.
        let results = self.0.sql("create temp table t (n int); insert into t values (5) returning n; select n from t; drop table t").await;
        assert_eq!(results[1].affected_rows, Some(1));
        assert_eq!(results[2].data.fields[0].name, "n");
    }

    async fn recovers_after_errors(&self) {
        let options = QueryOptions {
            tab: Some(5),
            ..QueryOptions::default()
        };
        let db = &self.0.db;
        for _ in 0..10 {
            assert!(
                db.query("begin; select 1; select nope", &QueryOptions::default())
                    .await
                    .is_err()
            );
            // The driver cannot send data for this, so the connection cannot be used again.
            assert!(
                db.query("copy test_param from stdin", &QueryOptions::default())
                    .await
                    .is_err()
            );
        }
        db.reserve(5).await.unwrap();
        db.begin(5).await.unwrap();
        assert!(db.query("select nope", &options).await.is_err());
        let error = db.query("select 1", &options).await.unwrap_err();
        assert!(error.to_string().contains("current transaction is aborted"));
        db.rollback(5).await.unwrap();
        assert!(db.query("select 1", &options).await.is_ok());
        db.release(5).await.unwrap();
        assert_eq!(self.0.rows("select 1 as a").await.rows, [[Value::Int(1)]]);
    }

    async fn running(&self, text: &str) -> usize {
        let sql = format!(
            "select 1 from pg_stat_activity where state = 'active' and pid != pg_backend_pid() and query like '%{text}%'"
        );
        self.0.rows(&sql).await.rows.len()
    }

    async fn stops_unread_stream(&self) {
        let stream = self
            .0
            .db
            .stream("select generate_series(1, 100000000) as unread", 10)
            .await
            .unwrap();
        assert_eq!(self.running("as unread").await, 1);
        drop(stream);
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        assert_eq!(self.running("as unread").await, 0);
    }

    async fn stops_dropped_query(&self) {
        let options = QueryOptions::default();
        let query = self
            .0
            .db
            .query("select pg_sleep(60) as abandoned", &options);
        let _ = tokio::time::timeout(std::time::Duration::from_millis(300), query).await;
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        assert_eq!(self.running("as abandoned").await, 0);
    }

    async fn truncates_all(&self) {
        self.0.db.truncate_all(None).await.unwrap();
        for table in ["people", "organizations", "orders"] {
            let rows = self
                .0
                .rows(&format!("select count(*) as n from {table}"))
                .await;
            assert_eq!(rows.rows, [[Value::Int(0)]]);
        }
    }
}

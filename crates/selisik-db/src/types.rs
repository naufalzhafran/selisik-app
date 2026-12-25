//! What the drivers return and accept, the same for every database.

use crate::Value;
use std::collections::BTreeMap;

/// The name of a table or another object in a database.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TableRef {
    pub schema: Option<String>,
    pub name: String,
}

impl TableRef {
    pub fn new(schema: Option<&str>, name: &str) -> Self {
        Self {
            schema: schema.filter(|schema| !schema.is_empty()).map(Into::into),
            name: name.into(),
        }
    }
}

impl From<&str> for TableRef {
    fn from(name: &str) -> Self {
        Self::new(None, name)
    }
}

/// What a database can do. The app hides what is off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features {
    pub routines: bool,
    pub comments: bool,
    pub properties: bool,
    pub partitions: bool,
    pub edit_partitions: bool,
    pub backups: bool,
    pub backup_to_directory: bool,
    pub restore: bool,
    pub nulls_not_distinct: bool,
    /// Transactions the user starts and ends.
    pub transactions: bool,
    pub ilike: bool,
}

/// Limits a list to some schemas, or to some databases.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NameFilter {
    /// Only this name. The lists below are ignored if set.
    pub name: Option<String>,
    pub only: Vec<String>,
    pub ignore: Vec<String>,
}

impl NameFilter {
    pub fn name(name: &str) -> Self {
        Self {
            name: Some(name.into()),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableKind {
    Table,
    View,
    MaterializedView,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub schema: Option<String>,
    pub name: String,
    pub kind: TableKind,
    /// Has partitions.
    pub partitioned: bool,
    /// Is a partition of another table.
    pub is_partition: bool,
}

impl Table {
    pub(crate) fn new(schema: Option<&str>, name: &str, kind: TableKind) -> Self {
        let TableRef { schema, name } = TableRef::new(schema, name);
        Self {
            schema,
            name,
            kind,
            partitioned: false,
            is_partition: false,
        }
    }

    pub fn table_ref(&self) -> TableRef {
        TableRef {
            schema: self.schema.clone(),
            name: self.name.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Column {
    pub schema: Option<String>,
    pub table: String,
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    /// The database fills the column in when it is left out.
    pub has_default: bool,
    /// Other attributes, such as `auto_increment`. MySQL only.
    pub extra: Option<String>,
    pub comment: Option<String>,
    pub position: u32,
    pub generated: bool,
    pub generation_expression: Option<String>,
    pub character_set: Option<String>,
    pub collation: Option<String>,
    pub is_array: bool,
    /// The values an enum column accepts, in order.
    pub enum_values: Option<Vec<String>>,
    pub binary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrimaryKeyColumn {
    pub name: String,
    pub position: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    Asc,
    Desc,
}

impl Direction {
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Asc => "ASC",
            Self::Desc => "DESC",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexColumn {
    pub name: String,
    pub direction: Direction,
    /// How many characters are indexed. MySQL only.
    pub prefix: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Index {
    pub id: String,
    pub name: String,
    pub columns: Vec<IndexColumn>,
    pub unique: bool,
    pub primary: bool,
    pub nulls_not_distinct: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trigger {
    pub name: String,
    pub timing: Option<String>,
    pub manipulation: Option<String>,
    pub action: Option<String>,
    pub condition: Option<String>,
    /// The whole statement that creates it. SQLite only.
    pub sql: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Partition {
    pub schema: Option<String>,
    pub name: String,
    pub expression: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ForeignKey {
    pub name: String,
    pub from: TableRef,
    /// More than one for a composite key, in the order of `to_columns`.
    pub from_columns: Vec<String>,
    pub to: TableRef,
    pub to_columns: Vec<String>,
    pub on_update: Option<String>,
    pub on_delete: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutineKind {
    Function,
    Window,
    Aggregate,
    Procedure,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RoutineParam {
    pub name: String,
    pub data_type: String,
    pub length: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Routine {
    /// Tells apart routines with the same name.
    pub id: String,
    pub schema: Option<String>,
    pub name: String,
    pub kind: RoutineKind,
    pub return_type: Option<String>,
    pub return_length: Option<u64>,
    /// `None` if the database does not tell.
    pub params: Option<Vec<RoutineParam>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableProperties {
    pub description: Option<String>,
    /// In bytes, except in SQLite and Redis, where it is a number of rows.
    pub size: u64,
    pub index_size: u64,
    pub indexes: Vec<Index>,
    pub relations: Vec<ForeignKey>,
    pub triggers: Vec<Trigger>,
    pub partitions: Vec<Partition>,
    pub owner: Option<String>,
    pub created_at: Option<String>,
    /// What the user has no permission to read.
    pub warnings: Vec<String>,
}

/// What `DROP`, `ALTER … RENAME` and `TRUNCATE` work on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Element {
    Table,
    View,
    MaterializedView,
    Database,
    Schema,
}

impl Element {
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Table => "TABLE",
            Self::View => "VIEW",
            Self::MaterializedView => "MATERIALIZED VIEW",
            Self::Database => "DATABASE",
            Self::Schema => "SCHEMA",
        }
    }
}

/// A column of a result.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Field {
    pub name: String,
    pub data_type: Option<String>,
    pub binary: bool,
}

pub type Row = Vec<Value>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rows {
    pub fields: Vec<Field>,
    pub rows: Vec<Row>,
}

impl Rows {
    /// The value in a row and a named column.
    pub fn get(&self, row: usize, column: &str) -> Option<&Value> {
        let index = self.fields.iter().position(|field| field.name == column)?;
        self.rows.get(row)?.get(index)
    }

    /// All values of a named column.
    pub fn column(&self, name: &str) -> Vec<&Value> {
        (0..self.rows.len())
            .filter_map(|row| self.get(row, name))
            .collect()
    }
}

/// The result of one statement.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueryResult {
    pub data: Rows,
    /// How many rows there were. More than in `data` if they were limited.
    pub row_count: u64,
    pub affected_rows: Option<u64>,
    /// Such as `SELECT` or `CREATE_TABLE`.
    pub command: String,
    /// The statement.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderBy {
    pub column: String,
    pub direction: Direction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Equal,
    NotEqual,
    Like,
    NotLike,
    Ilike,
    NotIlike,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    In,
    NotIn,
    IsNull,
    IsNotNull,
}

impl Operator {
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Equal => "=",
            Self::NotEqual => "!=",
            Self::Like => "LIKE",
            Self::NotLike => "NOT LIKE",
            Self::Ilike => "ILIKE",
            Self::NotIlike => "NOT ILIKE",
            Self::Less => "<",
            Self::LessOrEqual => "<=",
            Self::Greater => ">",
            Self::GreaterOrEqual => ">=",
            Self::In => "IN",
            Self::NotIn => "NOT IN",
            Self::IsNull => "IS NULL",
            Self::IsNotNull => "IS NOT NULL",
        }
    }
}

/// One line of the filter builder.
#[derive(Clone, Debug, PartialEq)]
pub struct Condition {
    pub column: String,
    pub operator: Operator,
    /// Several for `In` and `NotIn`, none for `IsNull` and `IsNotNull`.
    pub values: Vec<Value>,
    /// Joined to the line above with `OR` instead of `AND`.
    pub or: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Filter {
    Conditions(Vec<Condition>),
    /// What follows `WHERE`, written by the user.
    Sql(String),
}

impl Default for Filter {
    fn default() -> Self {
        Self::Conditions(Vec::new())
    }
}

/// Which rows of a table to read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableQuery {
    pub table: TableRef,
    /// All columns if empty.
    pub columns: Vec<String>,
    pub filter: Filter,
    pub order: Vec<OrderBy>,
    pub limit: Option<u64>,
    pub offset: Option<u64>,
}

/// Column names and values, in name order.
pub type RowData = BTreeMap<String, Value>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Insert {
    pub table: TableRef,
    pub rows: Vec<RowData>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub table: TableRef,
    /// The primary key of the row.
    pub keys: Vec<(String, Value)>,
    pub column: String,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Delete {
    pub table: TableRef,
    pub keys: Vec<(String, Value)>,
}

/// Edits made in the grid, saved together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    pub inserts: Vec<Insert>,
    pub updates: Vec<Update>,
    pub deletes: Vec<Delete>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewColumn {
    pub name: String,
    /// `autoincrement` stands for the database's own kind of numbering.
    pub data_type: String,
    pub nullable: bool,
    /// An SQL expression, so text needs quotes.
    pub default: Option<String>,
    pub extra: Option<String>,
    pub comment: Option<String>,
    pub primary_key: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ColumnChange {
    Rename(String),
    DataType(String),
    /// An SQL expression. `None` removes the default.
    Default(Option<String>),
    Nullable(bool),
    Comment(Option<String>),
    Extra(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AlterTable {
    pub table: TableRef,
    pub adds: Vec<NewColumn>,
    pub drops: Vec<String>,
    /// The column and its change. Several changes to a column use its old name.
    pub changes: Vec<(String, ColumnChange)>,
    /// All columns in their new order. MySQL only.
    pub reorder: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewIndex {
    pub name: Option<String>,
    pub columns: Vec<IndexColumn>,
    pub unique: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AlterIndexes {
    pub table: TableRef,
    pub adds: Vec<NewIndex>,
    pub drops: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewRelation {
    pub name: Option<String>,
    pub from_column: String,
    pub to: TableRef,
    pub to_column: String,
    pub on_update: Option<String>,
    pub on_delete: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AlterRelations {
    pub table: TableRef,
    pub adds: Vec<NewRelation>,
    pub drops: Vec<String>,
}

/// Names and expressions, such as `FOR VALUES FROM (1) TO (10)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AlterPartitions {
    pub table: TableRef,
    pub adds: Vec<(String, String)>,
    pub changes: Vec<(String, String)>,
    pub detaches: Vec<String>,
}

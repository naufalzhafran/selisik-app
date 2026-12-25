//! Turns what was typed into the structure lists into changes for a driver.

use crate::cell;
use crate::fields::Fields;
use crate::sheet::Row;
use selisik_db::sql::Dialect;
use selisik_db::{
    AlterIndexes, AlterPartitions, AlterRelations, AlterTable, ColumnChange, Direction, Driver,
    Index, IndexColumn, NewColumn, NewIndex, NewRelation, Result, TableRef, Value,
};

/// The changes of one list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Alter {
    /// Several run one after the other.
    Table(Vec<AlterTable>),
    Indexes(AlterIndexes),
    Relations(AlterRelations),
    Partitions(AlterPartitions),
    Create(TableRef, Vec<NewColumn>),
}

impl Alter {
    pub async fn sql(&self, driver: &dyn Driver) -> Result<String> {
        let sql = match self {
            Self::Table(steps) => {
                let mut sql = Vec::new();
                for step in steps {
                    sql.extend(driver.alter_table_sql(step).await?);
                }
                Some(sql.join("\n"))
            }
            Self::Indexes(spec) => driver.alter_indexes_sql(spec)?,
            Self::Relations(spec) => driver.alter_relations_sql(spec)?,
            Self::Partitions(spec) => driver.alter_partitions_sql(spec)?,
            Self::Create(table, columns) => Some(driver.create_table_sql(table, columns)?),
        };
        Ok(sql.unwrap_or_default())
    }

    pub async fn run(&self, driver: &dyn Driver) -> Result<()> {
        match self {
            Self::Table(steps) => {
                for step in steps {
                    driver.alter_table(step).await?;
                }
                Ok(())
            }
            Self::Indexes(spec) => driver.alter_indexes(spec).await,
            Self::Relations(spec) => driver.alter_relations(spec).await,
            Self::Partitions(spec) => driver.alter_partitions(spec).await,
            Self::Create(table, columns) => driver.create_table(table, columns).await,
        }
    }
}

/// Reads the cells of a row by the titles of their columns.
struct Reader<'a> {
    fields: &'a Fields,
    row: &'a Row,
}

impl Reader<'_> {
    fn value(&self, title: &str) -> &Value {
        let mut columns = self.fields.columns.iter();
        let index = columns.position(|column| column.title == title);
        index.map_or(&Value::Null, |index| &self.row.values[index])
    }

    fn text(&self, title: &str) -> String {
        cell::text(self.value(title)).trim().to_string()
    }

    /// `None` if it is NULL or empty.
    fn filled(&self, title: &str) -> Option<String> {
        let text = match self.value(title) {
            Value::Null => String::new(),
            value => cell::text(value),
        };
        (!text.trim().is_empty()).then_some(text)
    }

    fn is(&self, title: &str) -> bool {
        *self.value(title) == Value::Bool(true)
    }

    /// The first value of a row as it is in the database.
    fn saved_name(&self) -> Option<String> {
        self.row.saved.as_ref().map(|saved| cell::text(&saved[0]))
    }
}

fn readers(fields: &Fields) -> impl Iterator<Item = Reader<'_>> {
    let rows = fields.sheet.rows.iter();
    rows.map(move |row| Reader { fields, row })
}

fn needed(text: String, what: &str) -> std::result::Result<String, String> {
    match text.is_empty() {
        true => Err(format!("{what} cannot be empty")),
        false => Ok(text),
    }
}

fn new_column(row: &Reader<'_>) -> std::result::Result<NewColumn, String> {
    Ok(NewColumn {
        name: needed(row.text("Name"), "Name")?,
        data_type: needed(row.text("Type"), "Type")?,
        nullable: row.is("Nullable"),
        default: row.filled("Default Value"),
        extra: row.filled("Extra"),
        comment: row.filled("Comment"),
        primary_key: row.is("Primary"),
    })
}

pub(crate) fn new_columns(fields: &Fields) -> std::result::Result<Vec<NewColumn>, String> {
    if fields.sheet.rows.is_empty() {
        return Err("A table needs at least one column".into());
    }
    readers(fields).map(|row| new_column(&row)).collect()
}

pub(crate) fn columns(table: &TableRef, fields: &Fields) -> std::result::Result<Alter, String> {
    let mut steps = Vec::new();
    if fields.movable && fields.sheet.reordered() {
        // By itself, because it repeats the definitions the columns have now.
        let order = readers(fields).filter_map(|row| row.saved_name());
        steps.push(AlterTable {
            table: table.clone(),
            reorder: Some(order.collect()),
            ..AlterTable::default()
        });
    }
    let mut spec = AlterTable {
        table: table.clone(),
        ..AlterTable::default()
    };
    for row in readers(fields) {
        let Some(name) = row.saved_name() else {
            spec.adds.push(new_column(&row)?);
            continue;
        };
        if row.row.deleted {
            spec.drops.push(name);
            continue;
        }
        let saved = row.row.saved.iter().flatten();
        let values = saved.zip(&row.row.values).zip(&fields.columns);
        for ((before, now), column) in values {
            if before == now {
                continue;
            }
            let change = match column.title {
                "Name" => ColumnChange::Rename(needed(row.text("Name"), "Name")?),
                "Type" => ColumnChange::DataType(needed(row.text("Type"), "Type")?),
                "Nullable" => ColumnChange::Nullable(row.is("Nullable")),
                "Default Value" => ColumnChange::Default(row.filled("Default Value")),
                "Comment" => ColumnChange::Comment(row.filled("Comment")),
                "Extra" => ColumnChange::Extra(row.text("Extra")),
                _ => continue,
            };
            spec.changes.push((name.clone(), change));
        }
    }
    if !(spec.adds.is_empty() && spec.drops.is_empty() && spec.changes.is_empty()) {
        steps.push(spec);
    }
    Ok(Alter::Table(steps))
}

/// The columns of an index, as they are typed.
pub(crate) fn index_text(index: &Index) -> String {
    let columns = index.columns.iter().map(|column| {
        let mut text = column.name.clone();
        if let Some(prefix) = column.prefix {
            text += &format!("({prefix})");
        }
        if column.direction == Direction::Desc {
            text += " DESC";
        }
        text
    });
    columns.collect::<Vec<_>>().join(", ")
}

/// Reads `name, city DESC`, or `name(10)` in MySQL. A name can have commas or
/// spaces if it is one of `known`.
pub(crate) fn index_columns(text: &str, known: &[String], dialect: Dialect) -> Vec<IndexColumn> {
    let mut rest = text.trim();
    let mut columns = Vec::new();
    while !rest.is_empty() {
        let ends = |after: &str| {
            let after = after.trim_start().to_uppercase();
            after.is_empty()
                || after.starts_with([',', '('])
                || ["ASC", "DESC"].iter().any(|word| after.starts_with(word))
        };
        let whole = known
            .iter()
            .filter(|name| rest.strip_prefix(name.as_str()).is_some_and(ends));
        let start = whole.map(String::len).max().unwrap_or(0);
        let end = rest[start..].find(',').map_or(rest.len(), |at| start + at);
        let (mut part, next) = (rest[..end].trim(), rest.get(end + 1..).unwrap_or_default());
        rest = next.trim();
        let mut column = IndexColumn::default();
        for (word, direction) in [(" DESC", Direction::Desc), (" ASC", Direction::Asc)] {
            let cut = part.len().checked_sub(word.len());
            if let Some(cut) = cut.filter(|cut| part.is_char_boundary(*cut))
                && part[cut..].eq_ignore_ascii_case(word)
            {
                column.direction = direction;
                part = part[..cut].trim_end();
                break;
            }
        }
        let is_known = known.iter().any(|name| name == part);
        if dialect == Dialect::Mysql
            && !is_known
            && let Some((name, length)) = part
                .strip_suffix(')')
                .and_then(|part| part.rsplit_once('('))
            && let Ok(length) = length.trim().parse()
        {
            column.prefix = Some(length);
            part = name.trim_end();
        }
        if !part.is_empty() {
            column.name = part.into();
            columns.push(column);
        }
    }
    columns
}

/// The names of rows to remove, in the column that identifies them.
fn dropped(fields: &Fields, title: &str) -> Vec<String> {
    let mut columns = fields.columns.iter();
    let index = columns.position(|column| column.title == title);
    let rows = fields.sheet.rows.iter().filter(|row| row.deleted);
    rows.filter_map(|row| Some(cell::text(row.saved.as_ref()?.get(index?)?)))
        .collect()
}

pub(crate) fn indexes(
    table: &TableRef,
    fields: &Fields,
    known: &[String],
    dialect: Dialect,
) -> std::result::Result<Alter, String> {
    let new = readers(fields).filter(|row| row.row.saved.is_none());
    let adds = new.map(|row| {
        let columns = index_columns(&row.text("Columns"), known, dialect);
        let name = needed(row.text("Name"), "Name")?;
        if columns.is_empty() {
            return Err("Columns cannot be empty".to_string());
        }
        Ok(NewIndex {
            name: Some(name),
            columns,
            unique: row.is("Unique"),
        })
    });
    Ok(Alter::Indexes(AlterIndexes {
        table: table.clone(),
        adds: adds.collect::<std::result::Result<_, _>>()?,
        drops: dropped(fields, "Name"),
    }))
}

pub(crate) fn relations(table: &TableRef, fields: &Fields) -> std::result::Result<Alter, String> {
    let new = readers(fields).filter(|row| row.row.saved.is_none());
    let adds = new.map(|row| {
        // In the same schema, unless there is a field for it.
        let schema = row.filled("FK Schema").or_else(|| table.schema.clone());
        Ok(NewRelation {
            name: row.filled("Name"),
            from_column: needed(row.text("Column"), "Column")?,
            to: TableRef {
                schema,
                name: needed(row.text("FK Table"), "FK Table")?,
            },
            to_column: needed(row.text("FK Column"), "FK Column")?,
            on_update: row.filled("On Update"),
            on_delete: row.filled("On Delete"),
        })
    });
    Ok(Alter::Relations(AlterRelations {
        table: table.clone(),
        adds: adds.collect::<std::result::Result<_, String>>()?,
        drops: dropped(fields, "Name"),
    }))
}

pub(crate) fn partitions(table: &TableRef, fields: &Fields) -> std::result::Result<Alter, String> {
    let mut spec = AlterPartitions {
        table: table.clone(),
        detaches: dropped(fields, "Name"),
        ..AlterPartitions::default()
    };
    for row in readers(fields).filter(|row| !row.row.deleted) {
        let changed = row.row.saved.as_ref() != Some(&row.row.values);
        if changed {
            let list = match row.row.saved {
                Some(_) => &mut spec.changes,
                None => &mut spec.adds,
            };
            let name = needed(row.text("Name"), "Name")?;
            let expression = needed(row.text("Partition Expression"), "Partition Expression")?;
            list.push((name, expression));
        }
    }
    Ok(Alter::Partitions(spec))
}

/// What a new partition starts with, from one that exists: `FOR VALUES IN ('a')`
/// becomes `FOR VALUES IN ()`.
pub(crate) fn partition_template(expression: &str) -> String {
    let Some((start, _)) = expression.split_once('(') else {
        return expression.into();
    };
    let range = start.trim_end().to_uppercase().ends_with("FROM");
    format!("{start}(){}", if range { " TO ()" } else { "" })
}

/// The data types that are suggested.
pub(crate) fn data_types(dialect: Dialect, numbering: bool) -> Vec<String> {
    let types: &[&str] = match dialect {
        Dialect::Postgres => &[
            "serial",
            "smallserial",
            "bigserial",
            "int",
            "int2",
            "int4",
            "int8",
            "smallint",
            "integer",
            "bigint",
            "decimal",
            "numeric",
            "real",
            "float",
            "float4",
            "float8",
            "double precision",
            "money",
            "character varying(255)",
            "varchar(255)",
            "character(8)",
            "char(8)",
            "text",
            "citext",
            "hstore",
            "bytea",
            "bit",
            "varbit",
            "bit varying",
            "timetz",
            "timestamptz",
            "timestamp",
            "timestamp without time zone",
            "timestamp with time zone",
            "date",
            "time",
            "time without time zone",
            "time with time zone",
            "interval",
            "bool",
            "boolean",
            "enum",
            "point",
            "line",
            "lseg",
            "box",
            "path",
            "polygon",
            "circle",
            "cidr",
            "inet",
            "macaddr",
            "tsvector",
            "tsquery",
            "uuid",
            "xml",
            "json",
            "jsonb",
            "int4range",
            "int8range",
            "numrange",
            "tsrange",
            "tstzrange",
            "daterange",
            "geometry",
            "geography",
            "cube",
            "ltree",
        ],
        Dialect::Mysql => &[
            "bit",
            "int",
            "int unsigned",
            "integer",
            "integer unsigned",
            "tinyint",
            "tinyint unsigned",
            "smallint",
            "smallint unsigned",
            "mediumint",
            "mediumint unsigned",
            "bigint",
            "bigint unsigned",
            "float",
            "double",
            "double precision",
            "dec",
            "decimal",
            "numeric",
            "fixed",
            "bool",
            "boolean",
            "date",
            "datetime",
            "timestamp",
            "time",
            "year",
            "char(8)",
            "nchar",
            "national char",
            "varchar(255)",
            "nvarchar",
            "national varchar",
            "text",
            "tinytext",
            "mediumtext",
            "blob",
            "longtext",
            "tinyblob",
            "mediumblob",
            "longblob",
            "enum",
            "set",
            "json",
            "binary",
            "varbinary",
            "geometry",
            "point",
            "linestring",
            "polygon",
            "multipoint",
            "multilinestring",
            "multipolygon",
            "geometrycollection",
        ],
        Dialect::Sqlite => &[
            "int",
            "int2",
            "int8",
            "integer",
            "tinyint",
            "smallint",
            "mediumint",
            "bigint",
            "decimal",
            "numeric",
            "float",
            "double",
            "real",
            "double precision",
            "datetime",
            "varying character",
            "character",
            "native character",
            "char(8)",
            "varchar(255)",
            "nchar",
            "nvarchar2",
            "unsigned big int",
            "boolean",
            "blob",
            "text",
            "clob",
            "date",
        ],
    };
    let numbering = numbering.then_some("autoincrement");
    let types = numbering.into_iter().chain(types.iter().copied());
    types.map(str::to_uppercase).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, direction: Direction, prefix: Option<u32>) -> IndexColumn {
        IndexColumn {
            name: name.into(),
            direction,
            prefix,
        }
    }

    #[test]
    fn reads_index_columns() {
        let known = ["id".to_string(), "last, first".into(), "f(1)".into()];
        let read = |text| index_columns(text, &known, Dialect::Mysql);
        let (asc, desc) = (Direction::Asc, Direction::Desc);
        assert_eq!(read(""), []);
        assert_eq!(
            read("id, last, first desc, note(10) DESC, f(1),"),
            [
                column("id", asc, None),
                column("last, first", desc, None),
                column("note", desc, Some(10)),
                column("f(1)", asc, None),
            ]
        );
        assert_eq!(
            index_columns("lower(name)", &[], Dialect::Postgres),
            [column("lower(name)", asc, None)]
        );
    }

    #[test]
    fn writes_index_columns_as_they_are_read() {
        let index = Index {
            id: String::new(),
            name: "i".into(),
            columns: vec![
                column("a", Direction::Desc, Some(4)),
                column("b", Direction::Asc, None),
            ],
            unique: false,
            primary: false,
            nulls_not_distinct: false,
        };
        let text = index_text(&index);
        assert_eq!(text, "a(4) DESC, b");
        assert_eq!(index_columns(&text, &[], Dialect::Mysql), index.columns);
    }

    #[test]
    fn starts_partitions_from_another() {
        let list = partition_template("FOR VALUES IN ('a', 'b')");
        assert_eq!(list, "FOR VALUES IN ()");
        let range = partition_template("FOR VALUES FROM ('2024-01-01') TO ('2025-01-01')");
        assert_eq!(range, "FOR VALUES FROM () TO ()");
        assert_eq!(partition_template("DEFAULT"), "DEFAULT");
    }
}

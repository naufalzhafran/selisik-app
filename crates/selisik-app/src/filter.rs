//! The filters of a table, as text to edit and as they are stored with a tab.

use crate::cell;
use selisik_db::{Condition, Filter, Operator, Value};
use serde_json::{Value as Json, json};

/// The operators with their stored name and label.
pub(crate) const OPERATORS: [(Operator, &str, &str); 14] = [
    (Operator::Equal, "=", "equals"),
    (Operator::NotEqual, "!=", "does not equal"),
    (Operator::Like, "like", "like"),
    (Operator::NotLike, "not like", "not like"),
    (Operator::Ilike, "ilike", "ilike"),
    (Operator::NotIlike, "not ilike", "not ilike"),
    (Operator::Less, "<", "less than"),
    (Operator::LessOrEqual, "<=", "less than or equal"),
    (Operator::Greater, ">", "greater than"),
    (Operator::GreaterOrEqual, ">=", "greater than or equal"),
    (Operator::In, "in", "in"),
    (Operator::NotIn, "not in", "not in"),
    (Operator::IsNull, "is", "is null"),
    (Operator::IsNotNull, "is not", "is not null"),
];

pub(crate) fn label(operator: Operator) -> &'static str {
    let found = OPERATORS.iter().find(|(other, ..)| *other == operator);
    found.map_or("", |(_, _, label)| label)
}

pub(crate) fn is_list(operator: Operator) -> bool {
    matches!(operator, Operator::In | Operator::NotIn)
}

/// Whether the operator needs no value.
pub(crate) fn is_null_check(operator: Operator) -> bool {
    matches!(operator, Operator::IsNull | Operator::IsNotNull)
}

/// The values as one line of text to edit.
pub(crate) fn values_text(values: &[Value]) -> String {
    values.iter().map(cell::text).collect::<Vec<_>>().join(",")
}

/// The condition for typed text. `None` if a value is missing.
pub(crate) fn condition(
    column: &str,
    operator: Operator,
    text: &str,
    or: bool,
) -> Option<Condition> {
    let values = if is_null_check(operator) {
        vec![]
    } else if is_list(operator) {
        let values = text.split(',').map(str::trim);
        values
            .filter(|value| !value.is_empty())
            .map(Into::into)
            .collect()
    } else {
        vec![text.into()]
    };
    let missing = !is_null_check(operator) && text.trim().is_empty();
    (!missing && !column.is_empty()).then(|| Condition {
        column: column.into(),
        operator,
        values,
        or,
    })
}

pub(crate) fn is_empty(filter: &Filter) -> bool {
    match filter {
        Filter::Sql(text) => text.trim().is_empty(),
        Filter::Conditions(conditions) => conditions.is_empty(),
    }
}

/// How a filter is stored. The conditions look the same as in the Electron app.
pub(crate) fn to_json(filter: &Filter) -> Option<Json> {
    if is_empty(filter) {
        return None;
    }
    let conditions = match filter {
        Filter::Sql(text) => return Some(text.as_str().into()),
        Filter::Conditions(conditions) => conditions,
    };
    let conditions = conditions.iter().map(|condition| {
        let name = OPERATORS
            .iter()
            .find(|(operator, ..)| *operator == condition.operator);
        let value = match condition.operator {
            Operator::In | Operator::NotIn => condition.values.iter().map(cell::json).collect(),
            _ => condition.values.first().map_or(Json::Null, cell::json),
        };
        json!({
            "field": condition.column,
            "type": name.map(|(_, name, _)| name),
            "value": value,
            "op": if condition.or { "OR" } else { "AND" },
        })
    });
    Some(conditions.collect())
}

fn value(json: &Json) -> Value {
    match json {
        Json::Null => Value::Null,
        Json::Bool(value) => Value::Bool(*value),
        Json::Number(number) => number
            .as_i64()
            .map_or_else(|| Value::Decimal(number.to_string()), Value::Int),
        Json::String(text) => text.as_str().into(),
        other => Value::Json(other.clone()),
    }
}

/// Reads a stored filter. Leaves out what it does not know.
pub(crate) fn from_json(json: &Json) -> Filter {
    if let Json::String(text) = json {
        return Filter::Sql(text.clone());
    }
    let read = |item: &Json| {
        let name = item["type"].as_str()?;
        let (operator, ..) = OPERATORS.iter().find(|(_, other, _)| *other == name)?;
        let (column, or) = (item["field"].as_str()?, item["op"] == "OR");
        match &item["value"] {
            Json::Array(list) if is_list(*operator) => Some(Condition {
                column: column.into(),
                operator: *operator,
                values: list.iter().map(value).collect(),
                or,
            }),
            other => {
                let mut read = condition(column, *operator, &cell::text(&value(other)), or)?;
                if let [only] = read.values.as_mut_slice()
                    && !is_list(*operator)
                {
                    *only = value(other);
                }
                Some(read)
            }
        }
    };
    let items = json.as_array().map(Vec::as_slice).unwrap_or_default();
    Filter::Conditions(items.iter().filter_map(read).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_filters() {
        let conditions = vec![
            condition("id", Operator::In, "1, 2,", false).unwrap(),
            condition("name", Operator::IsNull, "", true).unwrap(),
            Condition {
                column: "total".into(),
                operator: Operator::Equal,
                values: vec![5.into()],
                or: false,
            },
        ];
        let filter = Filter::Conditions(conditions);
        assert_eq!(from_json(&to_json(&filter).unwrap()), filter);
        let raw = Filter::Sql("id = 1".into());
        assert_eq!(from_json(&to_json(&raw).unwrap()), raw);
        assert_eq!(to_json(&Filter::default()), None);
        assert_eq!(condition("id", Operator::Equal, " ", false), None);
    }

    #[test]
    fn reads_filters_of_the_electron_app() {
        let stored = json!([
            {"field": "id", "type": "=", "value": "3", "op": "AND"},
            {"field": "id", "type": "in", "value": "4,5"},
            {"field": "id", "type": "=", "value": ""},
            {"field": "id", "type": "unknown", "value": "1"},
        ]);
        let Filter::Conditions(read) = from_json(&stored) else {
            panic!("conditions expected");
        };
        assert_eq!(read.len(), 2);
        assert_eq!(read[0].values, ["3".into()]);
        assert_eq!(read[1].values, ["4".into(), "5".into()]);
    }
}

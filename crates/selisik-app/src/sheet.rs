//! The rows of a grid with the changes that are not saved yet.

use selisik_db::{
    Changes, Column, Delete, Insert, Row as Values, RowData, Rows, TableRef, Update, Value,
};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    /// Stays the same while rows are added and removed above it.
    pub id: u64,
    pub values: Values,
    /// As in the database. `None` for a row that is not there yet.
    pub saved: Option<Values>,
    pub deleted: bool,
    /// Which columns of a new row were filled in. The database fills the others.
    given: BTreeSet<usize>,
}

#[derive(Clone, Debug)]
enum Change {
    Value {
        row: u64,
        column: usize,
        old: (Value, bool),
        new: (Value, bool),
    },
    Deleted {
        row: u64,
        on: bool,
    },
    Added {
        at: usize,
        row: Row,
    },
    Removed {
        at: usize,
        row: Row,
    },
    Moved {
        from: usize,
        to: usize,
    },
}

/// A new value for a row and a column.
pub(crate) type Edit = (usize, usize, Value);

#[derive(Clone, Debug, Default)]
pub(crate) struct Sheet {
    pub columns: Vec<Column>,
    /// The columns of the primary key.
    pub keys: Vec<usize>,
    pub rows: Vec<Row>,
    /// Whether the last attempt to save failed. Ends with the next change.
    pub failed: bool,
    next_id: u64,
    undo: Vec<Vec<Change>>,
    redo: Vec<Vec<Change>>,
}

impl Sheet {
    pub fn new(columns: Vec<Column>, keys: Vec<usize>, rows: Vec<Values>) -> Self {
        let rows = (0..).zip(rows).map(|(id, values)| Row {
            id,
            saved: Some(values.clone()),
            values,
            deleted: false,
            given: BTreeSet::new(),
        });
        let rows: Vec<_> = rows.collect();
        Self {
            columns,
            keys,
            next_id: rows.len() as u64,
            rows,
            ..Self::default()
        }
    }

    fn row(&mut self, id: u64) -> Option<&mut Row> {
        self.rows.iter_mut().find(|row| row.id == id)
    }

    pub fn is_edited(&self, row: usize, column: usize) -> bool {
        let row = &self.rows[row];
        let saved = row.saved.as_ref();
        !row.deleted && saved.is_some_and(|saved| saved[column] != row.values[column])
    }

    fn edited(&self) -> impl Iterator<Item = (usize, usize)> {
        let cells = (0..self.rows.len())
            .flat_map(|row| (0..self.columns.len()).map(move |column| (row, column)));
        cells.filter(|(row, column)| self.is_edited(*row, *column))
    }

    /// How many changes wait to be saved.
    pub fn pending(&self) -> usize {
        let whole = self.rows.iter();
        let whole = whole.filter(|row| row.deleted || row.saved.is_none());
        whole.count() + self.edited().count()
    }

    fn put(&mut self, change: &Change, forward: bool) {
        match (change, forward) {
            (Change::Value { row, column, .. }, _) => {
                let Change::Value { old, new, .. } = change else {
                    return;
                };
                let (value, given) = if forward { new } else { old };
                if let Some(row) = self.row(*row) {
                    row.values[*column] = value.clone();
                    match given {
                        true => row.given.insert(*column),
                        false => row.given.remove(column),
                    };
                }
            }
            (Change::Deleted { row, on }, _) => {
                if let Some(row) = self.row(*row) {
                    row.deleted = *on == forward;
                }
            }
            (Change::Added { at, row }, true) | (Change::Removed { at, row }, false) => {
                self.rows.insert(*at, row.clone());
            }
            (Change::Added { row, .. }, false) | (Change::Removed { row, .. }, true) => {
                self.rows.retain(|other| other.id != row.id);
            }
            (Change::Moved { from, to }, forward) => {
                let (from, to) = if forward { (*from, *to) } else { (*to, *from) };
                let row = self.rows.remove(from);
                self.rows.insert(to, row);
            }
        }
    }

    fn apply(&mut self, changes: Vec<Change>) {
        if changes.is_empty() {
            return;
        }
        for change in &changes {
            self.put(change, true);
        }
        self.undo.push(changes);
        self.redo.clear();
        self.failed = false;
    }

    /// Whether something was undone.
    pub fn undo(&mut self) -> bool {
        let Some(step) = self.undo.pop() else {
            return false;
        };
        for change in step.iter().rev() {
            self.put(change, false);
        }
        self.redo.push(step);
        self.failed = false;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else {
            return false;
        };
        for change in &step {
            self.put(change, true);
        }
        self.undo.push(step);
        self.failed = false;
        true
    }

    /// Changes cells in one step.
    pub fn set(&mut self, edits: Vec<Edit>) {
        let changes = edits.into_iter().filter_map(|(row, column, value)| {
            let row = &self.rows[row];
            let given = row.saved.is_none();
            let old = (row.values[column].clone(), row.given.contains(&column));
            let new = (value, given);
            (old != new).then_some(Change::Value {
                row: row.id,
                column,
                old,
                new,
            })
        });
        let changes = changes.collect();
        self.apply(changes);
    }

    /// Adds rows at the top. Columns without a value are left to the database.
    pub fn add(&mut self, rows: Vec<Vec<Option<Value>>>) {
        let mut changes = Vec::new();
        for (at, values) in rows.into_iter().enumerate() {
            let given = values.iter().enumerate();
            let given = given.filter_map(|(index, value)| value.is_some().then_some(index));
            let row = Row {
                id: self.next_id,
                given: given.collect(),
                values: values
                    .into_iter()
                    .map(|value| value.unwrap_or(Value::Null))
                    .collect(),
                saved: None,
                deleted: false,
            };
            self.next_id += 1;
            changes.push(Change::Added { at, row });
        }
        self.apply(changes);
    }

    /// Adds a filled in row at the end.
    pub fn append(&mut self, values: Values) {
        let row = Row {
            id: self.next_id,
            given: (0..values.len()).collect(),
            values,
            saved: None,
            deleted: false,
        };
        self.next_id += 1;
        let at = self.rows.len();
        self.apply(vec![Change::Added { at, row }]);
    }

    /// Puts a row at another place.
    pub fn move_row(&mut self, from: usize, to: usize) {
        if from != to && from.max(to) < self.rows.len() {
            self.apply(vec![Change::Moved { from, to }]);
        }
    }

    /// Whether rows of [`Self::new`] and [`Self::append`] were moved.
    pub fn reordered(&self) -> bool {
        !self.rows.is_sorted_by_key(|row| row.id)
    }

    /// Keeps a row after all that was marked to be deleted.
    pub fn keep(&mut self, row: usize) {
        if self.rows[row].deleted {
            let row = self.rows[row].id;
            self.apply(vec![Change::Deleted { row, on: false }]);
        }
    }

    /// The values of rows for new ones. The database makes a new key.
    pub fn copies(&self, rows: &[usize]) -> Vec<Vec<Option<Value>>> {
        let copy = |row: &usize| {
            let values = self.rows[*row].values.iter().enumerate();
            let value = |(index, value): (usize, &Value)| {
                let left_out = self.keys.contains(&index) || self.columns[index].generated;
                (!left_out).then(|| value.clone())
            };
            values.map(value).collect()
        };
        rows.iter().map(copy).collect()
    }

    /// Marks rows to be deleted, and drops their other changes. New rows go away.
    pub fn delete(&mut self, rows: &[usize]) {
        let mut changes = Vec::new();
        // From the end, so that the places of new rows stay right.
        for index in rows.iter().copied().collect::<BTreeSet<_>>().iter().rev() {
            let row = &self.rows[*index];
            let Some(saved) = &row.saved else {
                changes.push(Change::Removed {
                    at: *index,
                    row: row.clone(),
                });
                continue;
            };
            if row.deleted {
                continue;
            }
            for (column, (old, new)) in row.values.iter().zip(saved).enumerate() {
                if old != new {
                    changes.push(Change::Value {
                        row: row.id,
                        column,
                        old: (old.clone(), false),
                        new: (new.clone(), false),
                    });
                }
            }
            changes.push(Change::Deleted {
                row: row.id,
                on: true,
            });
        }
        self.apply(changes);
    }

    /// Drops all changes.
    pub fn discard(&mut self) {
        self.rows.retain(|row| row.saved.is_some());
        self.rows.sort_by_key(|row| row.id);
        for row in &mut self.rows {
            row.deleted = false;
            if let Some(saved) = &row.saved {
                row.values.clone_from(saved);
            }
        }
        self.forget();
    }

    fn forget(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.failed = false;
    }

    /// The key a row has in the database.
    pub fn key(&self, row: usize) -> Vec<(String, Value)> {
        let row = &self.rows[row];
        let values = row.saved.as_ref().unwrap_or(&row.values);
        let key = |column: &usize| (self.columns[*column].name.clone(), values[*column].clone());
        self.keys.iter().map(key).collect()
    }

    /// The edited cells, in the order of the updates. Keys come last, because
    /// the other updates find the row by the old one.
    pub fn updates(&self) -> Vec<(usize, usize)> {
        let mut cells: Vec<_> = self.edited().collect();
        cells.sort_by_key(|(_, column)| self.keys.contains(column));
        cells
    }

    pub fn changes(&self, table: &TableRef) -> Changes {
        let updates = self.updates().into_iter().map(|(row, column)| Update {
            table: table.clone(),
            keys: self.key(row),
            column: self.columns[column].name.clone(),
            value: self.rows[row].values[column].clone(),
        });
        let deletes = (0..self.rows.len()).filter(|row| self.rows[*row].deleted);
        let deletes = deletes.map(|row| Delete {
            table: table.clone(),
            keys: self.key(row),
        });
        let new = self.rows.iter().filter(|row| row.saved.is_none());
        let rows: Vec<_> = new.map(|row| self.inserted(row)).collect();
        let insert = Insert {
            table: table.clone(),
            rows,
        };
        Changes {
            updates: updates.collect(),
            deletes: deletes.collect(),
            inserts: match insert.rows.is_empty() {
                true => vec![],
                false => vec![insert],
            },
        }
    }

    fn inserted(&self, row: &Row) -> RowData {
        let given = row.given.iter().filter(|index| {
            let empty = match &row.values[**index] {
                Value::Null => true,
                Value::Text(text) => text.is_empty(),
                _ => false,
            };
            !self.columns[**index].generated && !(empty && self.keys.contains(index))
        });
        given
            .map(|index| {
                (
                    self.columns[*index].name.clone(),
                    row.values[*index].clone(),
                )
            })
            .collect()
    }

    /// Whether the rows have to be read again after saving.
    pub fn needs_reload(&self) -> bool {
        self.rows
            .iter()
            .any(|row| row.deleted || row.saved.is_none())
            || self.edited().any(|(_, column)| self.keys.contains(&column))
    }

    /// Takes over the rows as they were saved, one result for each update.
    /// Returns the cells that changed.
    pub fn saved(&mut self, results: &[Rows]) -> Vec<(u64, usize)> {
        let updates = self.updates();
        for (index, (row, _)) in updates.iter().enumerate() {
            let row = &mut self.rows[*row];
            if let Some(result) = results.get(index) {
                for (column, value) in self.columns.iter().zip(&mut row.values) {
                    if let Some(new) = result.get(0, &column.name) {
                        *value = new.clone();
                    }
                }
            }
        }
        for row in &mut self.rows {
            row.saved = Some(row.values.clone());
        }
        self.forget();
        updates
            .into_iter()
            .map(|(row, column)| (self.rows[row].id, column))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use selisik_db::Field;

    fn sheet() -> Sheet {
        let column = |name: &str| Column {
            name: name.into(),
            ..Column::default()
        };
        let rows = vec![
            vec![1.into(), "Ada".into(), "London".into()],
            vec![2.into(), "Grace".into(), Value::Null],
        ];
        Sheet::new(
            vec![column("id"), column("name"), column("city")],
            vec![0],
            rows,
        )
    }

    #[test]
    fn edits_and_undoes() {
        let mut sheet = sheet();
        let first = sheet.rows.clone();
        sheet.set(vec![(0, 1, "Eva".into()), (1, 2, "Oslo".into())]);
        assert_eq!(sheet.pending(), 2);
        assert!(sheet.is_edited(0, 1) && !sheet.is_edited(0, 2));
        // The old value is no change.
        sheet.set(vec![(0, 1, "Ada".into())]);
        assert_eq!(sheet.pending(), 1);
        assert!(sheet.undo() && sheet.undo() && !sheet.undo());
        assert_eq!(sheet.rows, first);
        assert!(sheet.redo());
        assert_eq!(sheet.pending(), 2);
        sheet.discard();
        assert_eq!(sheet.rows, first);
        assert!(!sheet.undo());
    }

    #[test]
    fn adds_and_deletes() {
        let mut sheet = sheet();
        sheet.set(vec![(1, 1, "Eva".into())]);
        let copies = sheet.copies(&[1]);
        assert_eq!(copies, [[None, Some("Eva".into()), Some(Value::Null)]]);
        sheet.add(copies);
        sheet.add(vec![vec![None; 3]]);
        assert_eq!((sheet.rows.len(), sheet.pending()), (4, 3));
        sheet.set(vec![(0, 2, "Rome".into())]);
        // A new row goes away, and the edit of the last one with it.
        sheet.delete(&[1, 3]);
        assert_eq!((sheet.rows.len(), sheet.pending()), (3, 2));
        let changes = sheet.changes(&"people".into());
        assert_eq!(changes.updates, []);
        assert_eq!(changes.deletes[0].keys, [("id".into(), 2.into())]);
        let rows = &changes.inserts[0].rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0], [("city".into(), "Rome".into())].into());
        assert!(sheet.needs_reload());
        assert!(sheet.undo());
        assert_eq!((sheet.rows.len(), sheet.pending()), (4, 3));
        assert_eq!(sheet.rows[1].values[1], "Eva".into());
        assert_eq!(sheet.rows[3].values[1], "Eva".into());
    }

    #[test]
    fn saves() {
        let mut sheet = sheet();
        sheet.set(vec![(1, 1, " eva ".into())]);
        assert!(!sheet.needs_reload());
        let fields = ["id", "name"].map(|name| Field {
            name: name.into(),
            ..Field::default()
        });
        let result = Rows {
            fields: fields.into(),
            rows: vec![vec![2.into(), "eva".into()]],
        };
        assert_eq!(sheet.saved(&[result]), [(1, 1)]);
        assert_eq!(sheet.rows[1].values[1], "eva".into());
        assert_eq!(sheet.pending(), 0);

        // The row is found by its old key, so that one changes last.
        sheet.set(vec![(0, 0, 9.into()), (0, 1, "Eva".into())]);
        let updates = sheet.changes(&"people".into()).updates;
        let columns: Vec<_> = updates.iter().map(|update| &update.column).collect();
        assert_eq!(columns, ["name", "id"]);
        assert!(updates.iter().all(|u| u.keys == [("id".into(), 1.into())]));
        assert!(sheet.needs_reload());
    }
}

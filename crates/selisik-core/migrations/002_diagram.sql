-- Where the user put the tables of a diagram, and which are hidden.
CREATE TABLE diagram (
  connection_id INTEGER NOT NULL REFERENCES connection (id) ON DELETE CASCADE,
  view TEXT NOT NULL, -- the database, and the schema or table it shows
  state TEXT NOT NULL, -- JSON
  PRIMARY KEY (connection_id, view)
) STRICT, WITHOUT ROWID;

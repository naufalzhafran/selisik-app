//! Fake data shaped like a film rental database.
use crate::grid::{ColumnInfo, Value};

const A: [&str; 8] = ["ACADEMY", "ALADDIN", "BIRD", "CHAMBER", "DESERT", "EAGLES", "FROZEN", "GHOST"];
const B: [&str; 7] = ["DINOSAUR", "CALENDAR", "INDEPENDENCE", "ITALIAN", "POSEIDON", "PANKY", "ISLAND"];
const TEXT: [&str; 5] = [
    "A Epic Drama of a Feminist And a Mad Scientist who must Battle a Teacher in The Canadian Rockies",
    "A Fast-Paced Documentary of a Pastry Chef And a Dentist",
    "A Thoughtful Panorama of a Database Administrator",
    "Une histoire d'été à Zürich, 日本語のテスト 🎬",
    "A Touching Saga of a Hunter And a Butler who must Discover a Butler in A Jet Boat",
];

pub fn columns() -> Vec<ColumnInfo> {
    let col = |name, kind, width| ColumnInfo { name, kind, width, primary: false, foreign: false };
    vec![
        ColumnInfo { primary: true, ..col("film_id", "int", 125.) },
        col("title", "varchar", 190.),
        col("description", "text", 330.),
        col("release_year", "int", 140.),
        ColumnInfo { foreign: true, ..col("language_id", "int", 140.) },
        ColumnInfo { foreign: true, ..col("original_language_id", "int", 190.) },
        col("rental_rate", "decimal", 140.),
        col("length", "int", 110.),
        col("replacement_cost", "decimal", 170.),
        col("rating", "varchar", 120.),
        col("special_features", "varchar", 220.),
        col("last_update", "varchar", 180.),
    ]
}

pub fn rows(n: usize) -> Vec<Vec<Value>> {
    let text = |s: &str| Value::Text(s.to_string().into());
    (0..n)
        .map(|i| {
            vec![
                Value::Int(i as i64 + 1),
                text(&format!("{} {}", A[i % A.len()], B[(i / 3) % B.len()])),
                text(TEXT[i % TEXT.len()]),
                Value::Int(1990 + (i * 7 % 35) as i64),
                Value::Int(1 + (i % 6) as i64),
                if i % 4 == 0 { Value::Int(2) } else { Value::Null },
                Value::Real(0.99 + (i % 3) as f64),
                Value::Int(46 + (i * 13 % 140) as i64),
                Value::Real(9.99 + (i % 20) as f64),
                text(["PG", "G", "NC-17", "PG-13", "R"][i % 5]),
                text(["Trailers", "Deleted Scenes,Commentaries", "Behind the Scenes"][i % 3]),
                text("2006-02-15 05:03:42"),
            ]
        })
        .collect()
}

pub const TABLES: [&str; 14] = [
    "actor", "address", "category", "city", "country", "customer", "film", "film_actor",
    "film_category", "inventory", "language", "payment", "rental", "store",
];

pub const SQL: &str = "-- Longest films in each category
select c.name, f.title, f.length
  from film f
  join film_category fc on fc.film_id = f.film_id
  join category c on c.category_id = fc.category_id
 where f.length > 120
   and f.rating in ('PG', 'PG-13')
   and f.original_language_id is null
 order by c.name, f.length desc
 limit 100;
";

pub fn schema() -> Vec<(&'static str, Vec<&'static str>)> {
    TABLES
        .iter()
        .map(|t| match *t {
            "film" => ("film", columns().iter().map(|c| c.name).collect()),
            "category" => ("category", vec!["category_id", "name", "last_update"]),
            "film_category" => ("film_category", vec!["film_id", "category_id", "last_update"]),
            t => (t, vec!["last_update"]),
        })
        .collect()
}

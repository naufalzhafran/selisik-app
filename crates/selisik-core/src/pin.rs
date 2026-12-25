//! The PIN that is asked for before connecting.

use crate::Result;
use crate::database::Database;
use rusqlite::OptionalExtension as _;

const COST: u32 = 12;

/// Takes about a quarter of a second, so not for the UI's thread.
pub fn hash_pin(pin: &str) -> std::result::Result<String, String> {
    bcrypt::hash(pin, COST).map_err(|error| error.to_string())
}

/// Whether the PIN is the one with this hash. As slow as making the hash.
pub fn is_pin(pin: &str, hash: &str) -> bool {
    bcrypt::verify(pin, hash).unwrap_or_default()
}

impl Database {
    /// The hash of the PIN, if there is one.
    pub fn pin_hash(&self) -> Result<Option<String>> {
        let sql = "SELECT hash FROM pin_lock";
        let hash = self.sql.query_row(sql, [], |row| row.get(0));
        Ok(hash.optional()?)
    }

    pub fn save_pin_hash(&self, hash: &str) -> Result<()> {
        let sql = "INSERT OR REPLACE INTO pin_lock (id, hash) VALUES (1, ?)";
        self.sql.execute(sql, [hash])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_the_pin() {
        let dir = tempfile::tempdir().unwrap();
        let database = Database::open(dir.path()).unwrap();
        assert_eq!(database.pin_hash().unwrap(), None);
        database.save_pin_hash("old").unwrap();
        database
            .save_pin_hash(&hash_pin("123456").unwrap())
            .unwrap();
        let hash = database.pin_hash().unwrap().unwrap();
        assert!(is_pin("123456", &hash) && !is_pin("123457", &hash));
        assert!(!is_pin("123456", "not a hash"));
        // Made by the Electron app's library.
        let old = "$2b$04$EGdrhbKUv8Oc9vGiXX0HQOxSg445d458Muh7DAHskb6QbtCvdxcie";
        assert!(is_pin("correctbatteryhorsestapler", old));
    }
}

//! Imports the Electron app's data and prints what was imported.
//!
//!     cargo run -p selisik-core --example import -- <old folder> <new folder>

use selisik_core::{import, paths};
use std::error::Error;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args_os().skip(1).map(PathBuf::from);
    let old = arguments.next().or_else(paths::electron_data_dir);
    let new = arguments.next().or_else(paths::data_dir);
    let (Some(old), Some(new)) = (old, new) else {
        return Err("No home folder".into());
    };
    let report = import::run(&old, &new)?;
    for item in report.items {
        println!("{}: {} of {}", item.name, item.imported, item.found);
        for (reason, count) in item.skipped {
            println!("  {count} left out: {reason}");
        }
    }
    for note in report.notes {
        println!("{note}");
    }
    println!("Imported into {}", new.display());
    Ok(())
}

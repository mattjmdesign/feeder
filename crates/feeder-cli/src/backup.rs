use std::path::Path;

use feeder_core::Store;
use feeder_core::backup;

use crate::error::CliResult;

const PRIVATE_NOTE: &str = "Backups can contain Curator profile data and tool sign-ins. Keep this folder private.";

pub(crate) fn run(dir: &Path, verify: bool) -> CliResult<()> {
    if verify {
        let report = backup::verify(dir)?;
        println!(
            "Backup is valid: schema {}, Feeder {}, {} ({} bytes).",
            report.schema_version,
            report.app_version,
            file_count(report.files),
            report.bytes
        );
        return Ok(());
    }
    let root = feeder_core::data_dir();
    if !root.join("feeder.db").is_file() {
        return Err("there is no Feeder data folder to back up yet; open Feeder once first".into());
    }
    let store = Store::open_read_only(&root)?;
    let report = backup::create(&store, dir)?;
    println!(
        "Backed up {} ({} bytes) to {} with schema {}.",
        file_count(report.files),
        report.bytes,
        report.dir.display(),
        report.schema_version
    );
    println!("{PRIVATE_NOTE}");
    Ok(())
}

pub(crate) fn restore(dir: &Path, dest: &Path) -> CliResult<()> {
    let report = backup::restore(dir, dest)?;
    println!(
        "Restored {} ({} bytes) to {} with schema {}.",
        file_count(report.files),
        report.bytes,
        report.dir.display(),
        report.schema_version
    );
    println!("Quit Feeder and connected tools before replacing the data folder with this one.");
    println!("{PRIVATE_NOTE}");
    Ok(())
}

fn file_count(count: usize) -> String {
    if count == 1 { "1 file".to_string() } else { format!("{count} files") }
}

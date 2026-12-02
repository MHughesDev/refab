//! Writes the protocol JSON Schema files: `refab-protocol-schema <dir>`.
//! Run through `just schema`.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: refab-protocol-schema <output dir>");
        return ExitCode::FAILURE;
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("cannot create {}: {e}", dir.display());
        return ExitCode::FAILURE;
    }
    for (name, schema) in refab_protocol::schema::schema_files() {
        let path = dir.join(name);
        if let Err(e) = std::fs::write(&path, refab_protocol::schema::render(&schema)) {
            eprintln!("cannot write {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

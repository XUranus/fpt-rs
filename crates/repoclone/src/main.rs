use std::path::PathBuf;
use std::process::ExitCode;

use repoclone::{clone_tree, CloneMode};

fn usage() -> ExitCode {
    eprintln!(
        "usage: repoclone <SOURCE_DIR> <DEST_DIR> [reflink|copy|hardlink]\n\
         default mode: reflink"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(src) = args.next() else {
        return usage();
    };
    let Some(dst) = args.next() else {
        return usage();
    };
    let mode = match args.next() {
        Some(value) => match CloneMode::parse(&value) {
            Some(mode) => mode,
            None => return usage(),
        },
        None => CloneMode::Reflink,
    };

    let src = PathBuf::from(src);
    let dst = PathBuf::from(dst);
    match clone_tree(&src, &dst, mode) {
        Ok(stats) => {
            println!(
                "cloned {} dirs, {} files, {} symlinks, {} bytes ({} reflinked) from {} to {}",
                stats.dirs,
                stats.files,
                stats.symlinks,
                stats.bytes,
                stats.reflinked,
                src.display(),
                dst.display()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("repoclone failed: {e}");
            ExitCode::from(1)
        }
    }
}

//! The program `rules`. It only calls the library.

use std::{ffi::OsString, path::Path, process::exit};

fn main() {
    let args = std::env::args_os().skip(1).map(OsString::into_string);
    exit(match args.collect::<Result<Vec<String>, _>>() {
        Ok(args) => rules::run(&args, Path::new("."), &mut std::io::stdout()),
        Err(word) => {
            println!("rules: {:?} isn't UTF-8 text", word.to_string_lossy());
            2
        }
    });
}

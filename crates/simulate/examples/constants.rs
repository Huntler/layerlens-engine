//! Writes the table of all constants of the simulation from their comments in the source:
//! `cargo run -p layerlens-simulate --example constants > CONSTANTS.md`
use std::path::{Path, PathBuf};

/// Every constant of a file before its tests: name, value and comment. One comment can stand for several in a row.
fn constants(source: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let (mut comment, mut fresh) = (String::new(), true);
    let mut lines = source.lines().take_while(|l| !l.starts_with("#[cfg(test)]"));
    while let Some(line) = lines.next() {
        if let Some(text) = line.strip_prefix("///") {
            if fresh {
                comment.clear();
            }
            fresh = false;
            comment = format!("{comment} {}", text.trim()).trim().to_string();
            continue;
        }
        fresh = true;
        let line = line.trim_start_matches("pub(crate) ").trim_start_matches("pub(super) ").trim_start_matches("pub ");
        let Some((name, rest)) = line.strip_prefix("const ").and_then(|l| l.split_once(':')) else {
            if !line.starts_with("#[") {
                comment.clear();
            }
            continue;
        };
        let mut value = rest.split_once('=').map_or("", |(_, v)| v).to_string();
        while !value.trim_end().ends_with(';') {
            let Some(more) = lines.next() else { break };
            value = format!("{} {}", value.trim_end(), more.trim());
        }
        let value = value.trim().trim_end_matches(';');
        // Tags of the random numbers say nothing about the print, and tables of points or materials are no single number.
        if !value.starts_with("0x") && value.len() < 60 {
            out.push((name.to_string(), value.to_string(), comment.clone()));
        }
    }
    out
}

fn main() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let list = |folder: &Path| std::fs::read_dir(folder).expect("the source").map(|f| f.expect("a file").path()).collect::<Vec<_>>();
    let mut files = list(&folder);
    // The parts of a module lie in a folder of its name.
    files.extend(list(&folder).iter().filter(|f| f.is_dir()).flat_map(|f| list(f)));
    files.retain(|f| f.extension().is_some_and(|e| e == "rs"));
    files.sort();
    let (mut all, mut guessed) = (0, 0);
    let mut text = String::new();
    for file in files {
        let own = constants(&std::fs::read_to_string(&file).expect("read"));
        if own.is_empty() {
            continue;
        }
        text += &format!(
            "\n## `{}`\n\n| Name | Value | What it is, unit, source |\n|---|---|---|\n",
            file.strip_prefix(&folder).unwrap_or(&file).to_string_lossy()
        );
        for (name, value, comment) in own {
            all += 1;
            guessed += usize::from(comment.contains("estimated"));
            text += &format!("| `{name}` | `{value}` | {} |\n", comment.replace('|', "\\|"));
        }
    }
    println!("# Constants of the simulation\n");
    println!("Written by `cargo run -p layerlens-simulate --example constants > CONSTANTS.md` from the comments in the source; do not edit.");
    println!("{all} constants, {guessed} of them marked as estimated: no source was found, or the value was set by eye. Numbers of the");
    println!("materials are in `materials.rs` and `polymer.rs`, those of the printers in `profiles.rs` and `config.rs`.");
    print!("{text}");
}

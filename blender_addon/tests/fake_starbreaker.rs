//! Fake `starbreaker` program for `test_character_cli_blender.py`.
//!
//! The test compiles this file with `rustc`, so the add-on starts a native
//! program on every platform (a `starbreaker.exe` on Windows, where a script
//! with a `#!` line cannot run). `--package=Slow` waits for Cancel; any other
//! call prints a `starbreaker.character_build` result that echoes its arguments.

use std::{env, thread, time::Duration};

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--package=Slow") {
        eprintln!("loading Data.p4k");
        thread::sleep(Duration::from_secs(60));
    }
    eprintln!("export done");
    let written: Vec<String> = args.iter().map(|arg| json_string(arg)).collect();
    println!(
        "{{\"schema\": \"starbreaker.character_build\", \"version\": 5, \"ok\": true, \
         \"package\": \"Me\", \"scene\": \"Packages/Me_LOD0_TEX0/scene.json\", \
         \"created\": true, \"files\": {{\"written\": [{}], \"kept\": []}}, \"errors\": []}}",
        written.join(", ")
    );
}

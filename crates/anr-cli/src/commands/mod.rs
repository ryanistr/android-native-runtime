pub mod app;
pub mod bench;
pub mod diag;
pub mod module;
pub mod profile;
pub mod root;
pub mod runtime;
pub mod snapshot;

use serde::Serialize;

pub fn print_output<T: Serialize>(json_mode: bool, value: &T, human_text: &str) {
    if json_mode {
        if let Ok(s) = serde_json::to_string_pretty(value) {
            println!("{s}");
        }
    } else {
        println!("{human_text}");
    }
}

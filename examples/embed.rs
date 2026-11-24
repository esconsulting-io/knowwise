//! Index a folder, search it, and print the search response as JSON.
//!
//! This writes the index to `<folder>/.knowwise`, as `knowwise up` does.
//!
//! `cargo run -p knowwise-core --example embed -- /path/to/folder liability`

use std::env;
use std::process::ExitCode;

use knowwise_core::{Index, IndexOptions, RefreshMode, SearchRequest};

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let Some(root) = args.next() else {
        eprintln!("usage: embed <folder> [query]");
        return ExitCode::from(2);
    };
    let query = args.next().unwrap_or_else(|| "the".into());
    let index = match Index::create(&root, IndexOptions::default()) {
        Ok(index) => index,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(err.code() as u8);
        }
    };
    if let Err(err) = index.update(&knowwise_core::UpdateOptions::default()) {
        eprintln!("{err}");
        return ExitCode::from(err.code() as u8);
    }
    let mut request = SearchRequest::new(query);
    request.refresh = RefreshMode::Disabled;
    match index.search(&request) {
        Ok(response) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&response).unwrap_or_default()
            );
            if response.hits.is_empty() {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(err.code() as u8)
        }
    }
}

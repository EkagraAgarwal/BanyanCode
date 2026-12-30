//! How long the code map's data takes to arrive from the running service:
//! `cargo run --release -p banyan-client --example graph_load -- <folder>`. It only reads.

use std::time::Instant;

use banyan_client::{Api, ApiError, discovery};
use futures::executor::block_on;

fn main() -> anyhow::Result<()> {
    let Some(dir) = std::env::args().nth(1) else { anyhow::bail!("Name the folder to read.") };
    let Some(endpoint) = block_on(discovery::discover())? else {
        anyhow::bail!("No running BanyanCode service was found.");
    };
    let api = Api::new(endpoint)?;
    for round in 1..=2 {
        println!("round {round}");
        let began = Instant::now();
        say("files", began, block_on(api.graph_files(&dir)).map(|rows| rows.len()));
        let one = Instant::now();
        say("nodes", one, block_on(api.graph_nodes(&dir, usize::MAX)).map(|rows| rows.len()));
        let one = Instant::now();
        say("edges", one, block_on(api.graph_edges(&dir, usize::MAX)).map(|rows| rows.len()));
        println!("  every row, one after another {} ms", began.elapsed().as_millis());
        let one = Instant::now();
        say("file graph", one, block_on(api.file_graph(&dir)).map(|graph| graph.files.len()));
    }
    Ok(())
}

fn say(what: &str, began: Instant, rows: Result<usize, ApiError>) {
    match rows {
        Ok(rows) => println!("  {what}: {rows} rows in {} ms", began.elapsed().as_millis()),
        Err(error) => println!("  {what}: {error}"),
    }
}

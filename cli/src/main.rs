#![deny(unsafe_code)]

use clap::Parser;

#[derive(Parser)]
#[command(name = "grain", version)]
struct Cli {}

fn main() {
    let _cli = Cli::parse();
}

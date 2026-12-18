//! The `cli` module is public, so a program built on the library can parse a
//! command line and take the convert arguments out of it. This test is such
//! a caller: it fails to compile if `Commands::Convert` stops carrying a
//! `ConvertArgs` by value (boxing it, for one, to quiet a size lint).

use clap::Parser;
use fluree_doc_cli::cli::{Cli, Commands, ConvertArgs};

#[test]
fn an_outside_caller_matches_the_convert_arguments_by_value() {
    let cli = Cli::try_parse_from(["fdoc", "convert", "report.pdf"]).unwrap();
    let Commands::Convert(ConvertArgs { inputs, .. }) = cli.command else {
        panic!("`fdoc convert` parsed to another command");
    };
    assert_eq!(inputs, [std::path::PathBuf::from("report.pdf")]);
}

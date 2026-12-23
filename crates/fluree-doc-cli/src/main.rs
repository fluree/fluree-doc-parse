// As in the library: only its `term` module writes to a terminal.
#![deny(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]

fn main() {
    std::process::exit(fluree_doc_cli::fdoc_main());
}

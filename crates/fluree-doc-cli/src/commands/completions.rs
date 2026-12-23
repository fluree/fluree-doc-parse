//! `fdoc completions` — shell completion scripts via clap_complete.

use clap::CommandFactory;

#[expect(
    clippy::disallowed_methods,
    reason = "the command's document, written as it is, not a message about it"
)]
pub fn run(shell: clap_complete::Shell) {
    let mut cmd = crate::cli::Cli::command();
    let name = cmd.get_name().to_string();
    clap_complete::generate(shell, &mut cmd, name, &mut std::io::stdout());
}

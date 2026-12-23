//! `fdoc` — command-line surface for the fluree-doc-parse extraction core.
//!
//! Structured as a library plus a thin binary so the command set can be
//! mounted as a subcommand of a larger Fluree CLI: embed [`cli::Commands`]
//! (or the whole [`cli::Cli`]) and dispatch through [`commands::run`].

// Only `term` writes to a terminal, so that every line is escaped; the
// crate's `clippy.toml` refuses `stdout` and `stderr` to the rest.
#![deny(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]

// First, so its `say!` and `show!` are in scope in every module after it.
#[macro_use]
mod term;

pub mod cli;
pub mod commands;
pub mod config;
pub(crate) mod escalate;
pub mod mode;

/// The `fdoc` binary: parse the command line, run the command, and return
/// the exit code. Every panic's message and clap's errors are written
/// escaped, as the commands' own lines are: an error quotes the arguments,
/// and a shell glob (`fdoc convert *`) puts file names nobody typed in
/// them. A program that mounts the commands calls [`commands::run`] and
/// keeps its own panic hook.
pub fn fdoc_main() -> i32 {
    fdoc_main_from(std::env::args_os())
}

/// [`fdoc_main`] on the command line `args` (the program's name first).
pub fn fdoc_main_from(args: impl IntoIterator<Item = std::ffi::OsString>) -> i32 {
    use clap::Parser;
    term::install_panic_hook();
    let args: Vec<std::ffi::OsString> = args.into_iter().collect();
    match cli::Cli::try_parse_from(&args) {
        Ok(cli) => commands::run(cli),
        Err(e) => term::clap_error(&e, args),
    }
}

/// The reader `convert` sends a file named `name` holding `data` to, as
/// `fluree_doc_read::detect` names it, and then where a file of that kind
/// goes (`"Record"`, `"XmlDocument(Xhtml)"`, or `"Kind"` for the reader of
/// its kind; `None` for the kinds read before a record is looked for), with
/// a reading plan given or not (`planned`): the dispatch `convert` makes,
/// for the fuzz targets under `fuzz/`. With no plan, a file the PDF reader
/// takes, or refuses past one of its limits, is that reader's (`"Kind"`):
/// `convert` gives it that reader before it looks for a record, which is
/// why this is the CLI's and not the library's (`fluree_doc_read::route`
/// names where it goes otherwise). Standard input is named `-`. Not part
/// of the command surface.
#[doc(hidden)]
pub fn dispatch(name: &str, data: &[u8], planned: bool) -> (String, Option<String>) {
    use fluree_doc_read::{Kind, Route};
    let path = std::path::Path::new(name);
    let kind = commands::common::input_kind(path, data);
    let read_first = matches!(
        kind,
        Kind::Transcript
            | Kind::Email
            | Kind::Mhtml
            | Kind::Image
            | Kind::Media
            | Kind::Xps
            | Kind::Unsupported
    );
    let route = (!read_first).then(|| {
        use commands::convert::Dispatched;
        let args = commands::compat(path.into(), cli::Format::Md);
        let cfg = commands::common::TierConfig::default();
        match commands::convert::dispatch(path, data.to_vec(), kind, planned, &cfg, &args) {
            Dispatched::Pdf(_) | Dispatched::Refused(_) => format!("{:?}", Route::Kind),
            Dispatched::Route(route, _) => format!("{route:?}"),
        }
    });
    (format!("{kind:?}"), route)
}

/// What `convert --parse-attachments` makes of each file `email` carries,
/// down through attached messages, handed to `each` as it is made: each
/// converted to the output the caller reads for
/// (`fluree_doc_model::budget::converting_to`; DoCO outside it), within
/// what the message leaves of the budget, as `convert` converts it, with no
/// OCR and no model, its first four pages at most. A file no reader takes
/// is not handed. For the fuzz targets under `fuzz/`: the e-mail target
/// reads a message's files through it, so a file a message carries meets
/// the reader `convert` hands it to, on the budget `convert` gives it. Not
/// part of the command surface.
#[doc(hidden)]
pub fn convert_attachments(
    email: &fluree_doc_email::Email,
    mut each: impl FnMut(Result<String, String>),
) {
    use clap::Parser;
    use fluree_doc_model::budget::{output, Output};
    let format = match output() {
        Output::Doco => "doco",
        Output::Text => "text",
        Output::Flat => "md",
    };
    let Ok(cli) = cli::Cli::try_parse_from(["fdoc", "convert", "attachment", "-f", format]) else {
        return;
    };
    let cli::Commands::Convert(args) = cli.command else {
        return;
    };
    let cfg = commands::common::TierConfig::default();
    let mut read = |f: &fluree_doc_email::AttachedFile, _depth: usize| {
        let out =
            commands::convert::convert_carried(f, &cfg, &args, None, Some(&[1, 2, 3, 4]), true)?
                .map(commands::convert::Rendered::into_string);
        let kept = out.as_ref().map(|_| ()).map_err(Clone::clone);
        each(out);
        Some(kept)
    };
    commands::convert::walk_carried(email, &mut read);
}

#[cfg(test)]
mod tests {
    use fluree_doc_model::budget::{converting_to, within, Output};

    #[test]
    fn an_attachment_is_converted_by_the_reader_convert_hands_it_to() {
        // A long body, so that what the message holds is more than the
        // CSV needs.
        let body = "See the orders attached. ".repeat(1000);
        let mail = format!(
            "From: Alex Sample <alex@example.com>\r\nSubject: Orders\r\n\
                    MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
                    --b\r\nContent-Type: text/plain\r\n\r\n{body}\r\n\
                    --b\r\nContent-Type: text/csv\r\n\
                    Content-Disposition: attachment; filename=\"data.csv\"\r\n\r\n\
                    Region,Amount\r\nNorth,12\r\n\
                    --b\r\nContent-Type: application/octet-stream\r\n\
                    Content-Disposition: attachment; filename=\"deck.key\"\r\n\r\n\
                    PK\x03\x04\r\n--b--\r\n"
        );
        let email = fluree_doc_email::parse(mail.as_bytes()).unwrap();
        let converted = |output| {
            let mut out = Vec::new();
            converting_to(output, || {
                super::convert_attachments(&email, |r| out.push(r.unwrap()))
            });
            out
        };
        // A format with no reader is not handed; the CSV is, converted to
        // the output read for.
        let doco = converted(Output::Doco);
        assert_eq!(doco.len(), 1);
        assert!(
            doco[0].contains("\"doc:cellValue\": \"North\""),
            "{}",
            doco[0]
        );
        let md = converted(Output::Flat);
        assert!(md[0].contains("|North|12|"), "{}", md[0]);
        // Within what the message leaves: none, and the file is refused.
        let mut refused = Vec::new();
        within(held(&email), || {
            super::convert_attachments(&email, |r| refused.push(r))
        });
        assert_eq!(refused.len(), 1);
        let e = refused[0].as_ref().unwrap_err();
        assert!(e.contains("memory a document may take"), "{e}");
    }

    /// What `email` holds while its files are converted, at the budget's
    /// costs.
    fn held(email: &fluree_doc_email::Email) -> u64 {
        let mut b = fluree_doc_model::budget::Budget::default();
        b.spend_elements(email.elements.len() as u64).unwrap();
        for e in &email.elements {
            b.spend_text(&e.text).unwrap();
        }
        let files: usize = email.attachments.iter().map(|a| a.bytes.len()).sum();
        b.spend_bytes(files as u64).unwrap();
        fluree_doc_model::budget::MAX_MEMORY - b.memory_left()
    }
}

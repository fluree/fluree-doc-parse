//! Pictures described in the same command that converts them
//! (`--describe-images`): the engine chose what to send and with what
//! prompt (`fluree_doc_image::describe`); this sends it to the configured
//! model, several at once, and hands the answers back to be settled.
//!
//! Entered only with `--describe-images`, which [`check`] refuses without a
//! configured reader: without it, this module is never entered and the
//! binary makes no network connection.

use crate::config::Config;
use fluree_doc_image::describe::{self, Described, Describer, Request};

/// What stands between `config` and describing pictures, as the error
/// `--describe-images` gives: no reader configured, or one that cannot be
/// used. `None` when nothing does.
pub(crate) fn check(config: &Config) -> Option<String> {
    config.missing().map(|why| {
        format!(
            "--describe-images asks the configured model reader, and {why}: \
             configure one with `fdoc config gemini`"
        )
    })
}

/// Describe the `requests` of the document `stem` with the configured
/// reader, up to `escalation.concurrency` at once, and settle the answers.
/// Says on stderr, unless `quiet`, how many are about to be sent, and each
/// answer dropped with why. A reader that cannot be opened (a key file
/// that does not parse) drops them all, each `failed` with why, and is said
/// once: the document is read all the same, as without descriptions.
pub(crate) fn describe(
    stem: &str,
    requests: Vec<Request>,
    config: &Config,
    quiet: bool,
) -> Described {
    if requests.is_empty() {
        return Described::default();
    }
    if !quiet {
        eprintln!(
            "note: {stem}: {} picture(s) to describe with {}",
            requests.len(),
            config.model()
        );
    }
    let gemini = &config.escalation.gemini;
    let opened = gemini
        .credentials
        .as_deref()
        .ok_or_else(|| "no credentials are set for gemini".to_string())
        .and_then(|c| super::gemini::Reader::open(c, gemini.project.as_deref(), config.model()));
    let described = match opened {
        Ok(reader) => send(requests, &reader, config.escalation.concurrency),
        Err(e) => {
            // Said once, not once for each picture: nothing was sent.
            if !quiet {
                eprintln!("warning: {stem}: no picture described: {e}");
            }
            let answers = requests.iter().map(|_| Err(e.clone())).collect();
            let mut d = describe::settle(requests, answers, Some(config.model().to_string()));
            d.dropped.clear();
            d
        }
    };
    if !quiet {
        for (image, why) in &described.dropped {
            eprintln!("warning: {stem}_{image}: no description: {why}");
        }
    }
    described
}

/// Send each of `requests` through `describer`, up to `workers` at once
/// (1 to 32), and settle the answers in the order of the requests.
pub(crate) fn send(requests: Vec<Request>, describer: &dyn Describer, workers: usize) -> Described {
    let workers = workers.clamp(1, 32);
    let answers = super::read_each(&requests, workers, |r| {
        describer.describe(&r.sent, &r.prompt)
    });
    describe::settle(requests, answers, describer.model())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluree_doc_image::describe::{Answer, Image};

    /// A model that answers by the image's width, slowly, counting how
    /// many it is sent at once.
    struct Fake {
        in_flight: std::sync::atomic::AtomicUsize,
        most: std::sync::atomic::AtomicUsize,
    }

    impl Describer for Fake {
        fn model(&self) -> Option<String> {
            Some("fake-model".into())
        }
        fn describe(&self, image: &Image, _: &str) -> Answer {
            use std::sync::atomic::Ordering::SeqCst;
            let now = self.in_flight.fetch_add(1, SeqCst) + 1;
            self.most.fetch_max(now, SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(20));
            self.in_flight.fetch_sub(1, SeqCst);
            match image.width {
                500 => Ok(Some("I'm sorry, I can't describe this.".into())),
                501 => Err("429 Too Many Requests".into()),
                w => Ok(Some(format!("A photograph {w} pixels wide."))),
            }
        }
    }

    fn request(width: u32) -> Request {
        Request {
            figures: vec![format!("figure-0-{width}")],
            image: format!("m{width}"),
            page: None,
            sent: Image {
                mime: "image/jpeg",
                bytes: vec![0xFF, 0xD8],
                width,
                height: 400,
            },
            prompt: describe::prompt(None),
        }
    }

    #[test]
    fn pictures_are_described_side_by_side_and_settled_in_order() {
        let fake = Fake {
            in_flight: Default::default(),
            most: Default::default(),
        };
        let requests = [600, 500, 700, 501, 800].map(request).to_vec();
        let d = send(requests, &fake, 3);
        assert!(fake.most.into_inner() > 1);
        let kept: Vec<&str> = d.elements.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(
            kept,
            [
                "A photograph 600 pixels wide.",
                "A photograph 700 pixels wide.",
                "A photograph 800 pixels wide.",
            ]
        );
        let dropped: Vec<Option<&str>> = d.readings.iter().map(|r| r.dropped.as_deref()).collect();
        assert_eq!(dropped, [None, Some("refused"), None, Some("failed"), None]);
        assert!(d
            .readings
            .iter()
            .all(|r| r.model.as_deref() == Some("fake-model")));
    }

    #[test]
    fn describing_without_a_reader_is_refused_by_name() {
        let why = check(&Config::default()).unwrap();
        assert!(why.contains("--describe-images"), "{why}");
        assert!(why.contains("no provider is set"), "{why}");
        assert!(why.contains("fdoc config gemini"), "{why}");
    }
}

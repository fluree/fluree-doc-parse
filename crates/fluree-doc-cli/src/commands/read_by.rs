//! Who reads a recording: what hears its speech, what reads its picture, and
//! whether a model may be called, decided once ([`ReadBy::decide`]) and asked
//! everywhere else.
//!
//! What is read on this machine goes nowhere: where Whisper or subtitles
//! give the speech and no model reads the picture, the decision holds no
//! [`Provider`], which nothing but this module makes and which a request
//! cannot be made without ([`crate::escalate::MediaReader::open`]). So is a
//! frame read: it is sent to a model only where [`ReadBy::calls`] says so.

use crate::cli::{ConvertArgs, SplitHow};
use crate::commands::common::TierConfig;
use crate::commands::hear::{self, WhisperSettings};
use crate::config::Config;
use fluree_doc_media::{Probe, Reading};
use std::path::Path;

/// What gives a recording's speech.
pub(super) enum Speech {
    /// Its subtitles, read already.
    Subtitles(Box<Reading>),
    Whisper(WhisperSettings),
    /// The model, or the answer it gave.
    Model,
}

/// What reads a recording's picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Picture {
    /// Nothing: it has none, or none of it is asked for.
    Unread,
    /// OCR on this machine, or readings given frame by frame.
    Here,
    /// The model, or the answer it gave.
    Model,
}

/// The configured model, where this recording may be sent to it.
pub(crate) struct Provider<'c>(&'c Config);

impl Provider<'_> {
    pub fn config(&self) -> &Config {
        self.0
    }
}

/// Where a model's reading of a recording comes from: its answer read from
/// a file, or the configured model called, in mode `vlm` alone.
pub(super) enum Answer<'c> {
    File(&'c Path),
    Call(Provider<'c>),
}

pub(super) struct ReadBy<'c> {
    speech: Speech,
    picture: Picture,
    /// Or why there is none, in words that say what to set.
    model: Result<Answer<'c>, String>,
}

impl<'c> ReadBy<'c> {
    /// Who reads the recording `probe`, whose speech `subtitles` gives where
    /// it has some to read. They are looked for once Whisper is known to be
    /// set right, should it be what hears the rest.
    ///
    /// Whisper chosen (`hear::chosen`), no model is asked for the picture
    /// either. Beside subtitles one is, where it is asked for and one is
    /// there: only a model describes shots.
    pub fn decide(
        cfg: &'c TierConfig,
        args: &ConvertArgs,
        probe: &Probe,
        subtitles: impl FnOnce() -> Result<Option<Reading>, String>,
    ) -> Result<Self, String> {
        let whisper = hear::chosen(cfg, args)?;
        let model = answer(cfg, args);
        let frames = args.split == Some(SplitHow::Frames);
        let asked = args.on_screen || frames;
        let heard_here = whisper.is_some();
        let speech = match (subtitles()?, whisper) {
            (Some(said), _) => Speech::Subtitles(Box::new(said)),
            (None, Some(w)) => Speech::Whisper(w),
            (None, None) => Speech::Model,
        };
        let shots = args.describe_shots && !frames;
        let picture = match &speech {
            _ if !probe.has_video() => Picture::Unread,
            Speech::Model => Picture::Model,
            Speech::Subtitles(_) if !heard_here && (shots || asked && model.is_ok()) => {
                Picture::Model
            }
            _ if asked => Picture::Here,
            _ => Picture::Unread,
        };
        let by = ReadBy {
            speech,
            picture,
            model,
        };
        Ok(match by.here() {
            true => ReadBy {
                model: Err("this recording is read on this machine, and no model is called".into()),
                ..by
            },
            false => by,
        })
    }

    pub fn speech(&self) -> &Speech {
        &self.speech
    }

    pub fn picture(&self) -> Picture {
        self.picture
    }

    /// The speech its subtitles gave.
    pub fn subtitles(&self) -> Option<&Reading> {
        match &self.speech {
            Speech::Subtitles(said) => Some(said),
            _ => None,
        }
    }

    /// Whether all that is read of it is read on this machine.
    pub fn here(&self) -> bool {
        !matches!(self.speech, Speech::Model) && self.picture != Picture::Model
    }

    /// Where the model's reading comes from, or why it cannot be had.
    pub fn model(&self) -> Result<&Answer<'c>, String> {
        self.model.as_ref().map_err(String::clone)
    }

    /// Whether the configured model may be sent any of it.
    pub fn calls(&self) -> bool {
        matches!(self.model, Ok(Answer::Call(_)))
    }
}

#[cfg(test)]
impl<'c> ReadBy<'c> {
    /// Of a recording whose picture `config`'s model may be sent.
    pub fn its_picture_by_the_model(config: &'c Config) -> Self {
        ReadBy {
            speech: Speech::Model,
            picture: Picture::Model,
            model: Ok(Answer::Call(Provider(config))),
        }
    }
}

/// Where a model's reading of a recording comes from, or why none can be
/// had: a model is called in mode `vlm` alone (`TierConfig::escalate`), and
/// the other modes send nothing.
fn answer<'c>(cfg: &'c TierConfig, args: &ConvertArgs) -> Result<Answer<'c>, String> {
    if let Some(dir) = cfg.tier_results.as_deref() {
        return Ok(Answer::File(dir));
    }
    const ANSWER: &str =
        "or give the model's answer with --tier-results DIR (DIR/<stem>_media.json), or hear it \
         on this machine with --transcribe whisper";
    if args.no_escalate {
        return Err(format!(
            "a recording is read by a multimodal model, and --no-escalate calls none: \
             drop it, {ANSWER}"
        ));
    }
    match cfg.config.missing() {
        None if cfg.escalate => Ok(Answer::Call(Provider(&cfg.config))),
        // `--mode vlm` comes first: a long reason is cut in its middle where
        // it is said of an e-mail's attachment.
        None => Err(format!(
            "a recording is read only with `--mode vlm`, by the configured multimodal model, and \
             mode {} sends nothing: give it, {ANSWER}",
            cfg.mode
        )),
        Some(why) => Err(format!(
            "a recording is read with `--mode vlm`, by a multimodal model, and none is \
             configured ({why}): run `fdoc config gemini --credentials \
             <key.json>` (Vertex AI) or `--api-key-file <file>` (the Gemini API), {ANSWER}"
        )),
    }
}

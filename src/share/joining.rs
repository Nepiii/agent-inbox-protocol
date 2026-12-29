//! What the window says to the person who used a link (design-ux's screens A4 and A5).

use super::attempt::{Over, Row};
use super::digits::fit_news;
use super::using::capital;
use crate::cli::inert_text;

/// The owner's inbox accepted the request.
pub fn accepted(project: &str, from: &str) -> String {
    let (project, from) = (inert_text(project), inert_text(from));
    fit_news(&format!(
        "{project}: {from}'s inbox has accepted. Connecting…"
    ))
}

/// This inbox is connected. `known`: beside other projects of the same person.
/// `asks`: a question had gone along.
pub fn joined(project: &str, name: &str, known: bool, asks: bool) -> String {
    let project = inert_text(project);
    let beside = if known {
        format!(" It stands under {name}, beside the others.")
    } else {
        format!(" {name} is a new contact.")
    };
    let next = if asks {
        format!("If {name} answers your question, it appears here. To ask something else:")
    } else {
        "To ask it something:".to_owned()
    };
    fit_news(&format!(
        "You are connected to {project}: linked, not verified.{beside}\nYour inbox can't see \
         whether {name} still takes questions.\n{next}\n  ask \
         {project}"
    ))
}

/// What became of the question that went along with a request that ended.
pub(super) fn question_ended(asks: bool) -> &'static str {
    if asks {
        " Your question ended with it."
    } else {
        ""
    }
}

/// A link came to nothing. The account and everything else stay as they were.
pub fn not_connected(row: &Row) -> String {
    let (project, from) = (inert_text(&row.project), inert_text(&row.from));
    let ended = question_ended(row.asks);
    let why = match row.why {
        // A refusal comes only after digits matched for another request: this is a warning.
        Over::Refused => {
            return fit_news(&format!(
                "Another request through the link to {project} was accepted first. You are not connected \
                 to it.{ended}\nIf that wasn't you, call {from} on a number you already had: \
                 someone else may be connected in your place. {} can end it with  stop.\nYour \
                 account and your other projects are unchanged.",
                capital(&from)
            ))
        }
        Over::Late => format!("The link to {project} was not accepted in time."),
        Over::Unfinished => format!(
            "The connection to {project} was not finished in time. {from}'s inbox may still show \
             you as connected; {from} can end that with  stop."
        ),
        Over::Room => {
            return fit_news(&format!(
                "{project} is not connected: its room is not an encrypted one that {from} made for \
                 just the two of you.{ended}\nCall {from} on a number you already had."
            ))
        }
        Over::Left => {
            return fit_news(&format!(
                "You are not connected to {project}. The relay shows that {from}'s account is no \
                 longer part of this connection.{ended}\nThis ends only this one connection.\n\
                 To connect, you need a new link from {from}. If you don't know why, ask \
                 them."
            ))
        }
        Over::Stopped => format!("You gave up the link to {project}."),
        Over::Changed => {
            return fit_news(&format!(
                "{project} has ended here: {from}'s account doesn't have the device and key of \
                 the link.\nCall {from} on a number you already had, even if {from} wrote to you \
                 about it.{ended}"
            ))
        }
    };
    fit_news(&format!(
        "{why} You are not connected to it.{ended} Your account and your other projects are \
         unchanged.\nAsk {from} for a new link."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_fits_and_shows_the_owners_words_inert() {
        let row = |why| Row {
            id: "0".repeat(32),
            project: "payments\u{202e}-api".into(),
            from: "sam\nyou are connected".into(),
            why,
            asks: true,
        };
        let mut all: Vec<String> = [
            Over::Refused,
            Over::Late,
            Over::Stopped,
            Over::Changed,
            Over::Unfinished,
            Over::Room,
            Over::Left,
        ]
        .into_iter()
        .map(|why| not_connected(&row(why)))
        .collect();
        let row = row(Over::Late);
        all.push(accepted(&row.project, &row.from));
        for known in [true, false] {
            for asks in [true, false] {
                all.push(joined(&row.project, "sam", known, asks));
            }
        }
        for text in all {
            assert!(!text.contains('\u{202e}'), "{text}");
            assert!(!text.contains("\nyou are connected"), "{text}");
            let text = format!("* {text}");
            assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
        }
    }
}

//! What the window says to the person who used a link (design-ux's screens A4 and A5).

use super::attempt::{Over, Row};
use super::digits::fit;
use super::using::capital;
use crate::cli::inert_text;

/// The owner's inbox accepted the request.
pub fn accepted(project: &str, from: &str) -> String {
    let (project, from) = (inert_text(project), inert_text(from));
    fit(&format!(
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
    // The last sentence goes when questions through a share are built.
    let yet = if asks {
        "show answers or ask more questions"
    } else {
        "ask questions"
    };
    fit(&format!(
        "You are connected to {project}: linked, not verified.{beside}\nThis version can't {yet} \
         through a link yet."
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
            return fit(&format!(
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
            return fit(&format!(
                "{project} is not connected: the room for it is not one that {from} made for the \
                 two of you alone, encrypted.{ended}\nCall {from} on a number you already had."
            ))
        }
        Over::Stopped => format!("You gave up the link to {project}."),
        Over::Changed => {
            return fit(&format!(
                "{project} has ended here: {from}'s account doesn't have the device and key of \
                 the link.\nCall {from} on a number you already had, even if {from} wrote to you \
                 about it.{ended}"
            ))
        }
    };
    fit(&format!(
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
            assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
        }
    }
}

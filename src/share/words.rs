//! What the window says after an act on shares.

use time::OffsetDateTime;

use super::acts::{Done, LinkState, Row};
use super::attempt::Line;
use super::record::{same_project, End, Refused, Unused, MOST};
use crate::cli::inert_text;
use crate::cli::{local_end, local_end_at, local_exact};

/// The lines for what was done. For a link this is the message to send, without an example.
pub fn done(done: &Done) -> String {
    match done {
        Done::List {
            live,
            ended,
            unused,
            from,
            mine,
            contacts: _,
        } => {
            let mut text = ended_lines(ended);
            // What this inbox came for goes first.
            let theirs = super::using::list(mine);
            if !theirs.is_empty() {
                text.push_str(theirs.trim_start());
                text.push('\n');
            }
            text.push_str(&list(live, *unused, mine));
            if let Some(name) = from {
                text.push_str(&format!(
                    "\nPeople you share with see:  {}",
                    inert_text(name)
                ));
            }
            text
        }
        // Never from here: a link is shown only after `Act::Ready` (see the window).
        Done::Link { .. } => String::new(),
        Done::Stopped { row, still } => {
            let (project, whom) = (&row.project, &row.whom);
            let mut text = match row.link {
                LinkState::Unused(_) | LinkState::Claimed(_) | LinkState::Connecting => {
                    super::digits::fit(&format!(
                        "The link for {whom} no longer works. {whom} can't ask {project} with it."
                    ))
                }
                LinkState::None => format!("You no longer share {project} with {whom}."),
                LinkState::Connected => super::digits::fit(&format!(
                    "Your inbox no longer takes questions from {whom} about {project}. What {whom} \
                     already received stays with {whom}."
                )),
            };
            // Somebody is there who may go on asking, and hears nothing of the end.
            let used = matches!(row.link, LinkState::Connected | LinkState::Claimed(_));
            if used && !row.leaves {
                text.push_str(&cut_count(row));
                text.push_str(&super::digits::fit(&format!(
                    "\nYour inbox does not tell {whom} about this. If {whom} should know, tell \
                     them yourself."
                )));
            } else {
                text.push_str(&cut_short(row));
            }
            if !still.is_empty() {
                text.push_str(&format!("\nYou still share it with {}.", still.join(", ")));
            }
            text
        }
        // Asked and answered in the window, with the time it is there.
        Done::Look(..) | Done::Entered(..) | Done::Unsure(_) => String::new(),
        Done::WhichDigits(rows) => {
            let mut text = String::from("Several links wait for their digits. Name the one:\n");
            for row in rows {
                text.push_str(&format!("  digits {} {}\n", row.project, row.whom));
            }
            text + "Nothing was typed yet."
        }
        Done::Which { rows, link } => {
            let (command, end) = if *link {
                ("new link", "No link was made.")
            } else {
                ("stop", "Nothing was ended.")
            };
            let mut text = format!(
                "You share {} with {} people. Name the one you mean:\n",
                rows.first().map(|r| r.project.as_str()).unwrap_or_default(),
                rows.len()
            );
            let wide = rows.iter().map(|r| r.whom.chars().count()).max();
            let wide = wide.unwrap_or_default();
            for row in rows {
                text.push_str(&format!(
                    "  {command} {} {:<wide$}    {}\n",
                    row.project,
                    row.whom,
                    state(row)
                ));
            }
            text + end
        }
        Done::Guests { new, known, unused } => {
            let added = match (new, known) {
                (0, _) => "You have added these before. Nothing new was added.".to_owned(),
                (1, 0) => "1 invitation added. Saved in your inbox.".to_owned(),
                (n, 0) => format!("{n} invitations added. Saved in your inbox."),
                (n, k) => format!(
                    "{n} {} added. Saved in your inbox. You had added the other {k} before.",
                    if *n == 1 { "invitation" } else { "invitations" }
                ),
            };
            format!(
                "{added}\n{}\n\
                 Clear your clipboard, and delete your copy of the message or file they came in.\n\
                 Deleting it does not cancel the invitations.",
                unused_line(*unused)
            )
        }
        Done::Name(name) => format!(
            "From now on, new links say:  {}\nPeople who are connected already see no change.",
            inert_text(name)
        ),
        Done::Altered { row, made } => altered(row, *made),
        Done::Unread { row, made, guest } => {
            let what = if *made {
                "The message with its link is not shown. The share stays."
            } else {
                "No link was made. The share stays."
            };
            let again = if *guest {
                "To try again (this uses one more invitation):"
            } else {
                "To try again:"
            };
            unread(row, what, again, "new link")
        }
        Done::OtherDevice(row) => format!(
            "{}'s device or key is not the one you connected. No link was made.\n\
             Call {} on a number you already had. This version can't move a contact to\n\
             a new device or key.",
            row.whom, row.whom
        ),
        Done::Passed { folder } => format!(
            "The share would have ended by now, so nothing was shared.\n\
             To start again:  share {}",
            inert_text(folder)
        ),
        // Asked and said in the window.
        Done::Mine(_) | Done::Question(_) => String::new(),
        Done::WhichWay { rows, mine } => super::using::which(rows, mine),
        Done::Ready | Done::Told | Done::Still(_) => String::new(),
        Done::Refused(why) => refused(why),
    }
}

/// What stands before the message of a link that took the place of another.
pub fn replaced(row: &Row, again: bool, left: Option<usize>) -> String {
    if !again {
        return String::new();
    }
    let used = left.map_or(String::new(), |n| {
        format!("This used one more invitation. {n} left.\n")
    });
    format!(
        "The old link for {} no longer works. Send this new one.\n{used}",
        row.whom
    )
}

/// The message between two lines, and what to do if it goes wrong.
pub fn to_send(row: &Row, message: &str) -> String {
    let line = "-".repeat(70);
    format!(
        "Paste this to {}, privately:\n{line}\n{message}{line}\n\
         If they paste the line anywhere else, make a new one:\n  new link {} {}",
        row.whom, row.project, row.whom
    )
}

/// At an opening: who is still being connected, and what waits for that.
pub fn still_connecting(row: &Row) -> String {
    let saved = match row.saved {
        0 => String::new(),
        _ => " 1 saved answer waits to be sent.".to_owned(),
    };
    let text = super::digits::fit(&format!(
        "{} is still connecting to {}.{saved}",
        row.whom, row.project
    ));
    format!("{text}\nTo see it:  links")
}

/// A `stop` typed at another question that fits no share. `of`: a share there is. `searches`: a
/// line is searched for at that question.
pub fn fits_no_share(
    project: &str,
    whom: Option<&str>,
    of: (&str, &str),
    searches: bool,
) -> String {
    let with = whom.map_or(String::new(), |w| format!(" with {}", inert_text(w)));
    let mut text = super::digits::fit(&format!(
        "Nothing was stopped: you share no {}{with}.\nTo see what you share:  links\nTo stop \
         one, type for example:\n  stop {} {}",
        inert_text(project),
        of.0,
        of.1
    ));
    if searches {
        text.push_str("\nTo search for the word \"stop\", put another word first:  server stop");
    }
    text
}

/// What ended with a share without a word of the owner. Starts a line, if there is anything.
pub(super) fn cut_short(row: &Row) -> String {
    let whom = &row.whom;
    let mut text = cut_count(row);
    if row.leaves {
        let until = crate::cli::local_end(row.until);
        let what = match row.link {
            LinkState::Connected => "connection",
            _ => "unfinished connection",
        };
        text.push_str(&super::digits::fit(&format!(
            "\nYour inbox now tries to leave the {what}. If it can't at once, it \
             keeps trying while it runs, until {until}.\n\
             If that works, {whom} and the relay can see it, \
             and when. {whom} isn't told why: tell them yourself."
        )));
    } else if row.cut > 0 {
        text.push_str(&format!(" {whom} isn't told: tell them yourself."));
    }
    text
}

/// How many questions ended with it. Starts a line, if any did.
fn cut_count(row: &Row) -> String {
    match row.cut {
        0 => String::new(),
        1 => "\n1 question that waited has ended with it.".to_owned(),
        n => format!("\n{n} questions that waited have ended with it."),
    }
}

fn state(row: &Row) -> String {
    match row.link {
        LinkState::Unused(_) => "link not used yet".into(),
        LinkState::Claimed(Some(_)) => "someone used the link".into(),
        LinkState::Claimed(None) => "someone used the link; the digits are not typed yet".into(),
        LinkState::Connecting => {
            let more = match (row.saved, row.waiting) {
                (0, 0) => String::new(),
                (0, _) => "; 1 question waits".to_owned(),
                _ => "; 1 answer saved, not sent".to_owned(),
            };
            format!("connecting, waits for {}'s inbox{more}", row.whom)
        }
        LinkState::Connected => {
            let waits = match row.waiting {
                0 => String::new(),
                1 => ", 1 question waits".to_owned(),
                n => format!(", {n} questions wait"),
            };
            format!("connected{waits}")
        }
        LinkState::None => "no working link".into(),
    }
}

/// When it ends by itself: a line of its own, so that a long name of a project leaves room.
fn ends(row: &Row) -> String {
    match row.link {
        LinkState::Unused(until) => format!("the link ends {}", local_end(until)),
        LinkState::None => format!("the share ends {}", local_end(row.until)),
        _ => format!("ends {}", local_end(row.until)),
    }
}

/// A copy was changed. `made`: its link was made already.
fn altered(row: &Row, made: bool) -> String {
    format!(
        "The copy of {} for {} has changed.\n\
         That share has ended, and {}.{}\n\
         If you didn't change it, find out what did before you share it again:\n  \
         share {}",
        row.project,
        row.whom,
        if made {
            "its link does not work"
        } else {
            "no link was made"
        },
        cut_short(row),
        inert_text(&row.folder)
    )
}

/// The copy can't be read now, and nothing shows why. What did not happen for it, and the
/// command that tries again.
fn unread(row: &Row, what: &str, again: &str, command: &str) -> String {
    let (project, whom) = (&row.project, &row.whom);
    super::digits::fit(&format!(
        "The copy of {project} for {whom} can't be verified now. {what}\n\
         {again}\n  {command} {project} {whom}"
    ))
}

/// The same after the digits, which are asked for until `ends`.
pub fn unread_digits(row: &Row, ends: OffsetDateTime, now: OffsetDateTime) -> String {
    let ends = local_exact(ends, now);
    let what = format!("Nobody was connected, and this used no try. The digits work until {ends}.");
    unread(row, &what, "To try again:", "digits")
}

/// The shares that ended without the owner, each on lines of its own.
pub fn ended_lines(ended: &[Row]) -> String {
    let mut text = String::new();
    for row in ended {
        let (project, whom) = (&row.project, &row.whom);
        text.push_str(&match row.ended {
            Some(End::Altered) => altered(row, true) + "\n",
            // All of one contact's together, at the first of them.
            Some(End::Changed) => {
                let theirs = |r: &&Row| r.ended == Some(End::Changed) && r.whom == row.whom;
                let mut all = ended.iter().filter(theirs);
                if all.clone().next() != Some(row) {
                    continue;
                }
                let projects: Vec<String> = all.by_ref().map(|r| r.project.clone()).collect();
                super::digits::changed(whom, &projects) + "\n"
            }
            _ => format!(
                "{project} for {whom} has ended by itself, on {}.\n",
                local_end_at(row.until)
            ),
        });
    }
    text
}

/// A share takes no new questions: more were sent than can be kept apart from repeats. The
/// other side gets no refusal for one that has no place in the record.
pub fn closed(row: &Row) -> String {
    let (project, whom) = (&row.project, &row.whom);
    super::digits::fit_news(&format!(
        "{project} takes no new questions from {whom} any more: more came than this inbox can \
         keep track of.\nQuestions that already wait stay until they end.\n\
         {whom} isn't told about this: tell them yourself.\n\
         To take new ones, end this share, then share again. That also ends the questions \
         that wait.\n  stop {project} with {whom}\n  \
         share {}",
        inert_text(&row.folder)
    ))
}

/// What this inbox shares. `mine`: what others share with it.
fn list(live: &[Row], unused: Unused, mine: &[Line]) -> String {
    let mut text = String::new();
    if live.is_empty() {
        text.push_str("You share nothing now. To share a project:  share <folder>\n");
    }
    let mut people: Vec<&str> = live.iter().map(|r| r.whom.as_str()).collect();
    people.sort_unstable();
    people.dedup();
    for whom in people {
        text.push_str(&format!("{whom}\n"));
        for row in live.iter().filter(|r| r.whom == whom) {
            text.push_str(&format!("  {}    {}\n", row.project, state(row)));
            if let LinkState::Claimed(Some(until)) = row.link {
                let until = local_exact(until, OffsetDateTime::now_utc());
                text.push_str(&format!("    type the digits by {until}\n"));
            }
            text.push_str(&format!("    {}\n", ends(row)));
            let next = match row.link {
                LinkState::None => "For a new one:  new link",
                LinkState::Claimed(_) => "To type them:  digits",
                _ => continue,
            };
            text.push_str(&format!("    {next} {} {whom}\n", row.project));
        }
    }
    if let Some(row) = live.first() {
        let both = mine
            .iter()
            .any(|l| l.name == row.whom && same_project(&l.project, &row.project));
        let stop = super::talk::stop_command(&row.project, &row.whom, both);
        text.push_str(&format!("\nTo end one:  {stop}\n"));
    }
    if !live.is_empty() || unused.0 > 0 || mine.is_empty() {
        text.push_str(&unused_line(unused));
    }
    text.trim_end().to_owned()
}

/// What a failed `add invitations` says: it may have been saved or not.
pub const NOT_CONFIRMED: &str = "I can't confirm that the invitations were saved.\n\
                                 Keep your copy of the message or file. To check, type:  links";

/// The invitations not given out. Never how many people can be invited: the relay can
/// cancel an invitation, and this inbox does not hear of it.
fn unused_line(unused: Unused) -> String {
    match unused {
        (0, ..) | (_, None, _) => {
            "No unused invitations in this inbox. To invite someone new, ask your\n\
                                   relay's operator for more, then type:  add invitations"
                .into()
        }
        (1, Some(end), _) => format!(
            "1 unused invitation in this inbox.\nIt expires {}.",
            local_end(end)
        ),
        (n, Some(end), same) => format!(
            "{n} unused invitations in this inbox.\n{} {}.",
            if same {
                "They expire"
            } else {
                "The first expires"
            },
            local_end(end)
        ),
    }
}

fn refused(why: &Refused) -> String {
    let text = match why {
        Refused::Already => "You already share this project with that person.",
        Refused::OtherFolder => "You already share another folder under that name.",
        Refused::NoShare => "You don't share that. To see what you share:  links",
        Refused::NoInvitation => {
            "Each new person needs an invitation to your relay, and you have none left.\n\
             Ask your relay's operator for more, then type:  add invitations"
        }
        Refused::Expired => {
            return super::invitations::EXPIRED.into();
        }
        Refused::OtherCopy | Refused::Altered => {
            "The copy changed after its list was shown. Share it again."
        }
        Refused::Unread => "The copy can't be verified now. Share it again.",
        Refused::Connected => "That person is connected already, and needs no link.",
        // Said with the names, by the acts it can happen in.
        Refused::Changed => "The contact's device or key is not the one you connected.",
        Refused::Person => {
            return "Who that name means has changed since you were asked, so your yes doesn't count.\n\
                    Nothing was shared, and no invitation was used. To look again, type  share\n\
                    with the folder."
                .into()
        }
        Refused::Passed => "The share would have ended by now.",
        Refused::Over => {
            return "This link can't be used any more, so there is no message to send.\n\
                    To see what you share:  links"
                .into();
        }
        Refused::TooMany => return format!("That would be more than {MOST}. Nothing was changed."),
        Refused::Form => "That is not in the form this inbox can use.",
        Refused::Link(_) => "The link could not be made.",
    };
    format!("{text}\nNothing was changed.")
}

#[cfg(test)]
mod tests {

    use super::*;

    fn row(whom: &str, used: bool) -> Row {
        let at = OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap();
        Row {
            project: "payments-api".into(),
            folder: "/synthetic".into(),
            whom: whom.into(),
            until: at,
            link: if used {
                LinkState::Connected
            } else {
                LinkState::Unused(at)
            },
            revision: "synthetic".into(),
            ended: None,
            lost: None,
            link_id: None,
            waiting: 0,
            cut: 0,
            leaves: false,
            saved: 0,
        }
    }

    /// Every end on the owner's screens is that of the owner's clock, and the lines still fit.
    #[test]
    fn the_list_ends_on_the_clock_of_the_one_who_reads_it() {
        use crate::cli::times_tests::{on_clock, utc, PACIFIC};
        let me = "share::words::tests::the_list_ends_on_the_clock_of_the_one_who_reads_it";
        if !on_clock(me, PACIFIC) {
            return;
        }
        let until = utc("2027-01-03T02:12:45Z");
        let of = |link, project: &str| Row {
            link,
            until,
            project: project.into(),
            ..row("ana", true)
        };
        let long = "a".repeat(40);
        let mut rows = vec![
            of(LinkState::Connected, &long),
            of(LinkState::Unused(until), "one"),
            of(LinkState::None, "two"),
        ];
        rows[0].waiting = 12;
        let text = list(&rows, (2, Some(until), false), &[]);
        let end = "2 January, 18:12:45 (UTC-08:00)";
        for says in [
            format!("connected, 12 questions wait\n    ends {end}\n"),
            format!("link not used yet\n    the link ends {end}\n"),
            format!("no working link\n    the share ends {end}\n"),
            format!("The first expires {end}."),
        ] {
            assert!(text.contains(&says), "{says}: {text}");
        }
        assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
        let over = Row {
            ended: Some(End::Expired),
            ..of(LinkState::None, "one")
        };
        let says = "one for ana has ended by itself, on 2 January at 18:12:45 (UTC-08:00).\n";
        assert_eq!(ended_lines(&[over]), says);
        // The digits work for a shorter time than the share: both ends stand there, each as such.
        let soon = OffsetDateTime::now_utc() + time::Duration::hours(1);
        let digits = local_exact(soon, OffsetDateTime::now_utc());
        let text = list(
            &[of(LinkState::Claimed(Some(soon)), &long)],
            (1, Some(until), true),
            &[],
        );
        let says = format!(
            "  {long}    someone used the link\n    type the digits by {digits}\n    ends {end}\n    \
             To type them:  digits {long} ana\n"
        );
        assert!(text.contains(&says), "{text}");
        assert!(
            text.contains(&format!("inbox.\nIt expires {end}.")),
            "{text}"
        );
        assert!(digits.ends_with(" (UTC-08:00)") || digits.ends_with(" (UTC-07:00)"));
        let unread = unread_digits(&of(LinkState::None, "one"), until, until);
        assert!(unread.contains("work until today, 18:12:45"), "{unread}");
    }

    #[test]
    fn the_list_says_who_has_to_do_what() {
        let with = |link| {
            let row = Row {
                link,
                ..row("ana", true)
            };
            list(&[row], (0, None, true), &[])
        };
        let soon = OffsetDateTime::now_utc() + time::Duration::hours(1);
        for (link, state, next) in [
            (
                LinkState::None,
                "no working link\n    the share ends ",
                "    For a new one:  new link payments-api ana",
            ),
            (
                LinkState::Claimed(None),
                "someone used the link; the digits are not typed yet",
                "    To type them:  digits payments-api ana",
            ),
            (
                LinkState::Claimed(Some(soon)),
                "someone used the link\n    type the digits by to",
                "    To type them:  digits payments-api ana",
            ),
        ] {
            let text = with(link);
            let at = text.find(state).unwrap_or_else(|| panic!("{text}"));
            let after = 2 + usize::from(matches!(link, LinkState::Claimed(Some(_))));
            assert_eq!(text[at..].lines().nth(after), Some(next));
            assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
        }
        assert!(!with(LinkState::Connected).contains("For a new one"));
        let text = with(LinkState::Connecting);
        assert!(text.contains("  payments-api    connecting, waits for ana's inbox\n"));
        assert!(!text.contains("connected"), "{text}");
    }

    /// The same name both ways: the line offered says which one it ends.
    #[test]
    fn the_line_that_ends_a_share_means_one() {
        let theirs = |name: &str, project: &str| Line {
            id: "synthetic".into(),
            project: project.into(),
            theirs: project.into(),
            from: name.into(),
            name: name.into(),
            owner: format!("@{name}:relay.example"),
            digits: None,
            connected: true,
            linked: true,
            asks: false,
            question_until: None,
            unsent: false,
            unreached: false,
            leaving: None,
            until: None,
            open: 0,
            today: 0,
        };
        for (mine, stop) in [
            (vec![], "stop payments-api ana\n"),
            (vec![theirs("ana", "notes")], "stop payments-api ana\n"),
            (
                vec![theirs("bo", "payments-api")],
                "stop payments-api ana\n",
            ),
            (
                vec![theirs("ana", "Payments-API")],
                "stop payments-api with ana\n",
            ),
        ] {
            let text = list(&[row("ana", true)], (0, None, true), &mine);
            assert!(text.contains(&format!("To end one:  {stop}")), "{text}");
        }
    }

    #[test]
    fn a_copy_that_can_not_be_read_says_what_did_not_happen() {
        let row = row("ana", false);
        let at = row.until;
        let digits = unread_digits(&row, at, at - time::Duration::hours(1));
        assert!(
            digits.contains("this used no try. The digits work until"),
            "{digits}"
        );
        assert!(
            digits.ends_with("To try again:\n  digits payments-api ana"),
            "{digits}"
        );
        for (guest, again) in [
            (false, "To try again:"),
            (true, "To try again (this uses one more invitation):"),
        ] {
            let row = row.clone();
            let text = done(&Done::Unread {
                row,
                made: false,
                guest,
            });
            assert!(text.contains("No link was made."), "{text}");
            let end = format!("\n{again}\n  new link payments-api ana");
            assert!(text.ends_with(&end), "{text}");
            for text in [&text, &digits] {
                assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
            }
        }
    }

    #[test]
    fn a_share_that_takes_nothing_new_says_what_to_do() {
        let text = closed(&row("ana", true));
        assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
        assert!(text.contains("ana isn't told about this: tell them yourself.\n"));
        assert!(text.ends_with("\n  stop payments-api with ana\n  share /synthetic"));
    }

    #[test]
    fn a_changed_device_is_told_whole_in_every_list() {
        let over = |project: &str| Row {
            project: project.into(),
            ended: Some(End::Changed),
            ..row("ana", true)
        };
        let text = ended_lines(&[over("payments-api"), over("design-notes")]);
        assert_eq!(text.matches("Call ana").count(), 1, "{text}");
        let flat = text.replace('\n', " ");
        assert!(flat.contains("payments-api, design-notes."), "{text}");
    }

    #[test]
    fn every_answer_fits_the_window_and_says_what_happened() {
        let over = Row {
            ended: Some(End::Altered),
            ..row("cy", true)
        };
        let live = vec![row("ana", true), row("bo", false)];
        let list = |live: Vec<Row>, ended: Vec<Row>, guests| Done::List {
            mine: Vec::new(),
            contacts: Vec::new(),
            live,
            ended,
            unused: (guests, Some(OffsetDateTime::UNIX_EPOCH), true),
            from: None,
        };
        for (what, says) in [
            (list(vec![], vec![], 0), "You share nothing now."),
            (
                list(live.clone(), vec![over], 3),
                "The copy of payments-api for cy has changed",
            ),
            (
                list(live.clone(), vec![], 3),
                "3 unused invitations in this inbox.\nThey expire ",
            ),
            (
                Done::Which {
                    rows: live,
                    link: false,
                },
                "  stop payments-api ana    connected\n  stop payments-api bo     link not",
            ),
            (
                Done::Stopped {
                    row: row("ana", true),
                    still: vec!["bo".into()],
                },
                "Your inbox no longer takes questions from ana about payments-api. What ana\nalready received stays with ana.\nYour inbox does not tell ana about this. If ana should know, tell them yourself.\nYou still share it with bo.",
            ),
            (
                Done::Stopped {
                    row: row("bo", false),
                    still: vec![],
                },
                "The link for bo no longer works. bo can't ask payments-api with it.",
            ),
            (
                Done::Stopped {
                    row: Row {
                        link: LinkState::Claimed(None),
                        cut: 1,
                        ..row("bo", false)
                    },
                    still: vec![],
                },
                "with it.\n1 question that waited has ended with it.\nYour inbox does not tell bo about this. If bo should know, tell them yourself.",
            ),
            (
                Done::Stopped {
                    row: Row {
                        cut: 1,
                        leaves: true,
                        ..row("ana", false)
                    },
                    still: vec![],
                },
                "1 question that waited has ended with it.\nYour inbox now tries to leave the unfinished connection.",
            ),
            (Done::Refused(Refused::NoInvitation), "Nothing was changed."),
            (
                Done::Guests { new: 10, known: 0, unused: (10, Some(OffsetDateTime::UNIX_EPOCH), true) },
                "10 invitations added. Saved in your inbox.",
            ),
            (
                Done::Guests { new: 3, known: 7, unused: (4, Some(OffsetDateTime::UNIX_EPOCH), false) },
                "You had added the other 7 before.\n4 unused invitations in this inbox.\nThe first expires",
            ),
            (
                Done::Guests { new: 0, known: 2, unused: (1, Some(OffsetDateTime::UNIX_EPOCH), true) },
                "Nothing new was added.\n1 unused invitation in this inbox.\nIt expires",
            ),
            (Done::Name("Sam R".into()), "new links say:  Sam R"),
        ] {
            let text = done(&what);
            assert!(text.contains(says), "{says}: {text}");
            // Nobody hears of an unused link's end who could be told.
            let nobody = text.starts_with("The link for bo") && !text.contains("question");
            assert!(!nobody || !text.contains("does not tell"), "{text}");
            assert!(text.matches("tell them yourself").count() <= 1, "{text}");
            assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
        }
    }
}

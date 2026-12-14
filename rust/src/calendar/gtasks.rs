//! # Google task lists
//!
//! The [`Gtasks`] backend: a Google account's task lists as collections
//! taking tasks alone, their tasks as VTODO through io-gtasks' `ical`
//! projection.
//!
//! The Tasks API has no sync token: a round lists the tasks updated since
//! the greatest `updated` the last one saw, deleted and hidden ones
//! included (a task completed in Google's own apps is hidden), and a first
//! round lists them all. A deleted task stays listed only for a while, so
//! a round older than a day starts over in full, its absent tasks gone.
//!
//! A task holds a title, notes, a date-only due, a done flag and a parent:
//! everything else the phone keeps (its GTD state, categories, who it
//! waits on, the mail it came from) stays on the phone alone, laid back
//! over each read ([`overlay`]). Writes go `If-Match` on the task's ETag,
//! which Google honours (412, as on CalDAV).

use core::future::Future;
use std::pin::pin;

use ical::tree::cst::{IcalCst, IcalItem};
use io_free::io::Io;
use io_gtasks::v1::{
    rest::{
        tasklists::{
            GtasksTaskList,
            list::{GtasksTasklistListParams, gtasks_tasklist_list},
        },
        tasks::{
            GtasksTask, GtasksTaskStatus,
            delete::gtasks_task_delete,
            get::gtasks_task_get,
            insert::gtasks_task_insert,
            list::{GtasksTaskListParams, gtasks_task_list},
            patch::gtasks_task_patch,
        },
    },
    send::{GTASKS_API_BASE, GtasksSendError},
};
use io_http::coroutine::Http;
use jiff::Timestamp;

use crate::{
    calendar::{
        Calendar, Event, EventDelta, EventRef, child, child_mut, cst_of, edit::remove_named, line,
        scheduled, text,
    },
    client::{Auth, Client, Host, http::HttpWay},
    error::{BridgeError, coroutine_error},
    offline::default_role,
};

/// The vocabulary token of every Tasks coroutine.
const IO: Io<Http> = Io::new();

/// The page size asked for when listing, the API's ceiling.
const PAGE_SIZE: u32 = 100;

/// How long a round may go on from the last full listing: a deleted task
/// leaves the listing after a while Google does not state.
const FULL_EVERY_HOURS: i64 = 24;

/// The properties of a task Google keeps (io-gtasks' projection): every
/// other one of a phone's to-do is the phone's alone.
const KEPT: [&str; 11] = [
    "UID",
    "DTSTAMP",
    "LAST-MODIFIED",
    "SUMMARY",
    "DESCRIPTION",
    "STATUS",
    "COMPLETED",
    "DUE",
    "RELATED-TO",
    "X-GOOGLE-WEB-VIEW-LINK",
    "LINK",
];

/// A Google account's Tasks API, signed in to with an OAuth 2.0 token.
pub struct Gtasks<'c, H> {
    pub client: &'c mut Client<H>,
    pub token: &'c str,
}

impl<H: Host> Gtasks<'_, H> {
    /// Lists the user's task lists, as collections taking tasks alone.
    /// Collection URLs are left empty: the caller composes them.
    pub fn list_task_lists(&mut self) -> Result<Vec<Calendar>, BridgeError> {
        let auth = Auth::bearer(self.token);
        let mut lists = Vec::new();
        let mut page_token: Option<String> = None;

        loop {
            let params = GtasksTasklistListParams {
                max_results: Some(PAGE_SIZE),
                page_token: page_token.as_deref(),
            };
            let coroutine = gtasks_tasklist_list(IO, &auth, &params);
            let page = self.run(coroutine)?;
            lists.extend(page.items.into_iter().filter_map(task_list));
            match page.next_page_token {
                Some(next) if !next.is_empty() => page_token = Some(next),
                _ => break,
            }
        }

        Ok(lists)
    }

    /// One round over a list's tasks: those updated since `cursor`, else
    /// every one, each with its body. [`None`] when the cursor is unreadable
    /// or its full listing is over a day old, for the caller to list anew.
    ///
    /// The cursor is the greatest `updated` seen, then when the list was
    /// last listed in full, a space between.
    pub fn sync_tasks(
        &mut self,
        list: &str,
        cursor: Option<&str>,
    ) -> Result<Option<EventDelta>, BridgeError> {
        let Some((since, listed)) = read_cursor(cursor, Timestamp::now()) else {
            return Ok(None);
        };

        let auth = Auth::bearer(self.token);
        let mut changed = Vec::new();
        let mut bodies = Vec::new();
        let mut vanished = Vec::new();
        let mut watermark = since.clone();
        let mut page_token: Option<String> = None;

        loop {
            let params = GtasksTaskListParams {
                max_results: Some(PAGE_SIZE),
                page_token: page_token.as_deref(),
                show_completed: Some(true),
                show_deleted: true,
                show_hidden: true,
                updated_min: since.as_deref(),
                ..Default::default()
            };
            let coroutine = gtasks_task_list(IO, &auth, list, &params);
            let page = self.run(coroutine)?;

            for task in page.items {
                let Some(id) = task.id.clone() else { continue };
                if let Some(updated) = &task.updated
                    && watermark.as_deref().is_none_or(|mark| later(updated, mark))
                {
                    watermark = Some(updated.clone());
                }
                if task.deleted.as_option() == Some(&true) {
                    vanished.push(id);
                    continue;
                }
                changed.push(EventRef {
                    id: id.clone(),
                    etag: task.etag.clone(),
                });
                bodies.push(Event {
                    id,
                    etag: task.etag.clone(),
                    ical: task.to_ical(),
                    ical_base64: None,
                });
            }

            match page.next_page_token {
                Some(next) if !next.is_empty() => page_token = Some(next),
                _ => break,
            }
        }

        let token = format!("{} {listed}", watermark.unwrap_or_default());
        Ok(Some(EventDelta {
            changed,
            bodies,
            vanished,
            token: Some(token),
            complete: cursor.is_none(),
        }))
    }

    /// The iCalendar objects of the named tasks; a task gone is left out.
    pub fn read_tasks(&mut self, list: &str, ids: &[&str]) -> Result<Vec<Event>, BridgeError> {
        let auth = Auth::bearer(self.token);
        let mut events = Vec::with_capacity(ids.len());
        for id in ids {
            let coroutine = gtasks_task_get(IO, &auth, list, id);
            match self.try_run(coroutine)? {
                Ok(task) if task.deleted.as_option() != Some(&true) => events.push(Event {
                    id: id.to_string(),
                    etag: task.etag.clone(),
                    ical: task.to_ical(),
                    ical_base64: None,
                }),
                Ok(_) => {}
                Err(err) if err.status() == Some(404) => {}
                Err(err) => return Err(coroutine_error(&err)),
            }
        }
        Ok(events)
    }

    /// Files an iCalendar object as a task, answering the id Google gave it
    /// and its revision: an id the insert names is ignored.
    ///
    /// Nested under its parent where the object names one Google knows; a
    /// parent it does not know (a task the phone has not synced yet) files
    /// it at the top.
    pub fn create_task(&mut self, list: &str, ical: &str) -> Result<EventRef, BridgeError> {
        let auth = Auth::bearer(self.token);
        let task = GtasksTask::from_ical(ical.as_bytes()).map_err(|err| err.to_string())?;
        let parent = task.parent.clone();

        let coroutine = gtasks_task_insert(IO, &auth, list, &task, parent.as_deref(), None);
        let created = match self.try_run(coroutine)? {
            Ok(created) => created,
            Err(err) if parent.is_some() && matches!(err.status(), Some(400 | 404)) => {
                let coroutine = gtasks_task_insert(IO, &auth, list, &task, None, None);
                self.run(coroutine)?
            }
            Err(err) => return Err(coroutine_error(&err)),
        };

        Ok(EventRef {
            id: created.id.ok_or("Google answered a task with no id")?,
            etag: created.etag,
        })
    }

    /// Writes a task from an iCalendar object, `If-Match` on its ETag:
    /// title, notes, status, due and completion, what Google keeps. Answers
    /// the new revision.
    pub fn update_task(
        &mut self,
        list: &str,
        id: &str,
        ical: &str,
        if_match: Option<&str>,
    ) -> Result<Option<String>, BridgeError> {
        let auth = Auth::bearer(self.token);
        let task = GtasksTask::from_ical(ical.as_bytes()).map_err(|err| err.to_string())?;
        let coroutine = gtasks_task_patch(IO, &auth, list, id, &task, if_match);
        let updated = self.run(coroutine)?;

        Ok(updated.etag)
    }

    /// Deletes a task, `If-Match` on its ETag. Google deletes its subtasks
    /// with it.
    pub fn delete_task(
        &mut self,
        list: &str,
        id: &str,
        if_match: Option<&str>,
    ) -> Result<(), BridgeError> {
        let auth = Auth::bearer(self.token);
        let coroutine = gtasks_task_delete(IO, &auth, list, id, if_match);
        self.run(coroutine)?;
        Ok(())
    }

    /// Runs a Tasks coroutine to completion.
    fn run<T>(
        &mut self,
        coroutine: impl Future<Output = Result<T, GtasksSendError>>,
    ) -> Result<T, BridgeError> {
        self.try_run(coroutine)?
            .map_err(|err| coroutine_error(&err))
    }

    /// [`Self::run`] keeping the API's own error, so a caller can tell its
    /// status apart; the outer error is the transport's.
    fn try_run<T>(
        &mut self,
        coroutine: impl Future<Output = Result<T, GtasksSendError>>,
    ) -> Result<Result<T, GtasksSendError>, BridgeError> {
        let coroutine = pin!(coroutine);
        self.client.http(HttpWay::fixed(GTASKS_API_BASE), coroutine)
    }
}

/// A Google task list as a collection taking tasks alone.
fn task_list(list: GtasksTaskList) -> Option<Calendar> {
    let id = list.id.filter(|id| !id.is_empty())?;
    Some(Calendar {
        name: list
            .title
            .as_option()
            .cloned()
            .unwrap_or_else(|| id.clone()),
        id,
        url: String::new(),
        description: None,
        color: None,
        role: default_role(false),
        writable: true,
        vtodo: Some(true),
    })
}

/// Whether one RFC 3339 instant comes after another, a text compare when
/// either does not read.
fn later(left: &str, right: &str) -> bool {
    match (left.parse::<Timestamp>(), right.parse::<Timestamp>()) {
        (Ok(left), Ok(right)) => left > right,
        _ => left > right,
    }
}

/// A Google task as the phone holds it: `remote`, the task Google answered,
/// with the lines of `local`, the phone's copy, that Google has nowhere to
/// keep (its GTD state, categories, priority, who it waits on, the mail it
/// came from, when it was captured), so a read never takes them away.
///
/// A state Google folds is kept too: `IN-PROCESS` while Google says the
/// task is open, `CANCELLED` while it says done.
pub fn overlay(remote: &str, local: &str) -> Result<String, BridgeError> {
    let local_cst = cst_of(local)?.into_static();
    let Some(local_index) = scheduled(&local_cst).first().copied() else {
        return Ok(remote.to_string());
    };
    let local_todo = child(&local_cst, local_index);

    let mut cst = cst_of(remote)?.into_static();
    let Some(index) = scheduled(&cst).first().copied() else {
        return Ok(remote.to_string());
    };

    let status = |component: &IcalCst<'static>| {
        line(component, "STATUS").map(|line| line.raw_value_str().trim().to_ascii_uppercase())
    };
    let local_status = status(local_todo);
    let remote_status = status(child(&cst, index));
    let keep_status = matches!(
        (local_status.as_deref(), remote_status.as_deref()),
        (Some("IN-PROCESS"), None | Some("NEEDS-ACTION")) | (Some("CANCELLED"), Some("COMPLETED"))
    );

    let phone: Vec<IcalItem<'static>> = local_todo
        .items
        .iter()
        .filter(|item| match item {
            IcalItem::Prop(line) => {
                let name = line.name.get();
                !KEPT.iter().any(|kept| kept.eq_ignore_ascii_case(name))
                    || (keep_status && name.eq_ignore_ascii_case("STATUS"))
            }
            _ => false,
        })
        .cloned()
        .collect();
    if phone.is_empty() {
        return Ok(remote.to_string());
    }

    let component = child_mut(&mut cst, index);
    if keep_status {
        remove_named(component, "STATUS");
    }
    component.items.extend(phone);

    text(&cst)
}

/// Whether two VTODO bodies read the same in what Google keeps of a task.
pub fn same_task(left: &str, right: &str) -> bool {
    let kept = |ical: &str| {
        let task = GtasksTask::from_ical(ical.as_bytes()).ok()?;
        let done = task.status.as_option() == Some(&GtasksTaskStatus::Completed);

        Some((
            task.title.into_option().unwrap_or_default(),
            task.notes.into_option().unwrap_or_default(),
            task.due.into_option(),
            done,
        ))
    };

    match (kept(left), kept(right)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

/// What a round lists from `cursor` at `now`: the `updated` it lists
/// since, none for every task, and when the list was last listed in
/// full. [`None`] when the cursor is unreadable or stale ([`stale`]).
fn read_cursor(cursor: Option<&str>, now: Timestamp) -> Option<(Option<String>, Timestamp)> {
    let Some(cursor) = cursor else {
        return Some((None, now));
    };
    let mut parts = cursor.split(' ');
    let since = parts.next().filter(|part| !part.is_empty());
    let listed = parts.next().and_then(|part| part.parse::<Timestamp>().ok());
    match listed {
        Some(listed) if since.is_some() && !stale(listed, now) => {
            Some((since.map(str::to_string), listed))
        }
        _ => None,
    }
}

/// Whether the last full listing is a day old or more.
fn stale(listed: Timestamp, now: Timestamp) -> bool {
    now.duration_since(listed).as_secs() >= FULL_EVERY_HOURS * 3600
}

#[cfg(test)]
mod tests {
    use jiff::{Timestamp, ToSpan};

    use crate::calendar::gtasks::{later, overlay, read_cursor, same_task, stale};

    fn todo(lines: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:g1\r\n{lines}END:VTODO\r\n\
             END:VCALENDAR\r\n"
        )
    }

    #[test]
    fn a_read_keeps_what_google_has_no_place_for() {
        let remote = todo("SUMMARY:Call the plumber\r\nSTATUS:NEEDS-ACTION\r\n");
        let local = todo(
            "SUMMARY:Call\r\nCATEGORIES:waiting,@phone\r\nCONTACT:Sam\r\n\
             ATTACH:mid:abc@example.net\r\nCREATED:20261101T080000Z\r\n",
        );

        let read = overlay(&remote, &local).unwrap();

        assert!(read.contains("SUMMARY:Call the plumber\r\n"), "{read}");
        assert!(!read.contains("SUMMARY:Call\r\n"), "{read}");
        assert!(read.contains("CATEGORIES:waiting,@phone\r\n"), "{read}");
        assert!(read.contains("CONTACT:Sam\r\n"), "{read}");
        assert!(read.contains("ATTACH:mid:abc@example.net\r\n"), "{read}");
        assert!(read.contains("CREATED:20261101T080000Z\r\n"), "{read}");
    }

    #[test]
    fn in_progress_stands_while_google_says_open() {
        let remote = todo("STATUS:NEEDS-ACTION\r\n");
        let local = todo("STATUS:IN-PROCESS\r\n");

        let read = overlay(&remote, &local).unwrap();

        assert!(read.contains("STATUS:IN-PROCESS\r\n"), "{read}");
        assert!(!read.contains("NEEDS-ACTION"), "{read}");
    }

    #[test]
    fn done_on_google_wins_over_in_progress() {
        let remote = todo("STATUS:COMPLETED\r\n");
        let local = todo("STATUS:IN-PROCESS\r\n");

        let read = overlay(&remote, &local).unwrap();

        assert!(read.contains("STATUS:COMPLETED\r\n"), "{read}");
        assert!(!read.contains("IN-PROCESS"), "{read}");
    }

    #[test]
    fn nothing_to_lay_back_leaves_googles_task() {
        let remote = todo("SUMMARY:Buy ink\r\n");

        assert_eq!(overlay(&remote, &todo("SUMMARY:Ink\r\n")).unwrap(), remote);
    }

    #[test]
    fn a_task_reads_the_same_as_googles_copy_of_it() {
        let phone = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:local-1\r\n\
                     DTSTAMP:20261107T080000Z\r\nSUMMARY:Call the plumber\r\n\
                     DESCRIPTION:About the leak\\nunder the sink\r\n\
                     DUE;TZID=Europe/Paris:20261110T233000\r\nSTATUS:IN-PROCESS\r\n\
                     CATEGORIES:waiting\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
        let google = todo(
            "DTSTAMP:20261107T080102Z\r\nSUMMARY:Call the plumber\r\n\
             DESCRIPTION:About the leak\\nunder the sink\r\nSTATUS:NEEDS-ACTION\r\n\
             DUE;VALUE=DATE:20261110\r\n\
             X-GOOGLE-WEB-VIEW-LINK:https://tasks.google.com/task/g1\r\n",
        );

        assert!(same_task(phone, &google));
        assert!(same_task(&google, phone));
    }

    #[test]
    fn what_google_folds_reads_the_same() {
        for (phone, google) in [
            ("DESCRIPTION:\r\n", ""),
            ("STATUS:CANCELLED\r\n", "STATUS:NEEDS-ACTION\r\n"),
            (
                "COMPLETED:20261107T090000Z\r\n",
                "STATUS:COMPLETED\r\nCOMPLETED:20261107T090000Z\r\n",
            ),
            ("DUE:20261110T233000Z\r\n", "DUE;VALUE=DATE:20261110\r\n"),
        ] {
            let phone = todo(&format!("SUMMARY:Buy ink\r\n{phone}"));
            let google = todo(&format!("SUMMARY:Buy ink\r\n{google}"));

            assert!(same_task(&phone, &google), "{phone}");
        }
    }

    #[test]
    fn each_field_google_keeps_tells_tasks_apart() {
        let task = todo(
            "SUMMARY:Buy ink\r\nDESCRIPTION:Black\r\nDUE;VALUE=DATE:20261110\r\n\
             STATUS:NEEDS-ACTION\r\n",
        );

        for other in [
            "SUMMARY:Buy paper\r\nDESCRIPTION:Black\r\nDUE;VALUE=DATE:20261110\r\n",
            "SUMMARY:Buy ink\r\nDESCRIPTION:Blue\r\nDUE;VALUE=DATE:20261110\r\n",
            "SUMMARY:Buy ink\r\nDESCRIPTION:Black\r\nDUE;VALUE=DATE:20261111\r\n",
            "SUMMARY:Buy ink\r\nDESCRIPTION:Black\r\n",
            "SUMMARY:Buy ink\r\nDESCRIPTION:Black\r\nDUE;VALUE=DATE:20261110\r\n\
             STATUS:COMPLETED\r\n",
        ] {
            assert!(!same_task(&task, &todo(other)), "{other}");
        }
    }

    #[test]
    fn a_body_that_is_no_task_reads_as_no_other() {
        let event = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:e1\r\n\
                     SUMMARY:Buy ink\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

        assert!(!same_task(event, &todo("SUMMARY:Buy ink\r\n")));
        assert!(!same_task("", ""));
    }

    #[test]
    fn instants_compare_as_instants() {
        assert!(later(
            "2026-11-06T10:00:00.000Z",
            "2026-11-06T09:59:59.999Z"
        ));
        assert!(!later("2026-11-06T09:00:00Z", "2026-11-06T09:00:00Z"));
    }

    /// A first round lists every task from now; a later one lists what
    /// changed since its watermark, until its full listing is a day old.
    #[test]
    fn a_round_lists_from_its_cursor_until_it_ages_out() {
        let now: Timestamp = "2026-11-06T09:00:00Z".parse().unwrap();
        let cursor = "2026-11-06T08:30:00.000Z 2026-11-05T10:00:00Z";
        let listed: Timestamp = "2026-11-05T10:00:00Z".parse().unwrap();

        assert_eq!(read_cursor(None, now), Some((None, now)));
        assert_eq!(
            read_cursor(Some(cursor), now),
            Some((Some("2026-11-06T08:30:00.000Z".into()), listed))
        );
        assert_eq!(read_cursor(Some(cursor), listed + 24.hours()), None);
        assert_eq!(read_cursor(Some(" 2026-11-05T10:00:00Z"), now), None);
        assert_eq!(read_cursor(Some("2026-11-06T08:30:00Z"), now), None);
    }

    #[test]
    fn a_cursor_ages_out_after_a_day() {
        let listed: Timestamp = "2026-11-05T10:00:00Z".parse().unwrap();

        assert!(!stale(listed, listed + 23.hours()));
        assert!(stale(listed, listed + 24.hours()));
    }
}

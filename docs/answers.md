# Sending answers somewhere

PollBear can send each answer to a table in your own Supabase project, or to
any URL that takes a JSON `POST`. Nothing goes to PollBear's makers: there is
no server of ours in this.

Turn on the `http` feature and add a sink. It can be a table in your own
Supabase project, or any URL that accepts a JSON `POST`.

```rust
use pollbear::{App, http};

let app = App::new("com.example.editor", env!("CARGO_PKG_VERSION"));
bear.add_sink(
    http::supabase("https://abcdefgh.supabase.co", "sb_publishable_...").start(&app)?,
);
// or: http::webhook("https://example.com/hooks/pollbear").start(&app)?
```

For Supabase, run [`supabase/setup.sql`](../supabase/setup.sql) in the project's
SQL editor first. It creates the `pollbear_responses` table and makes it
insert-only for the publishable key. It is safe to run again, and worth doing
after updating PollBear: it brings an older table up to date.

One row arrives each time a card is shown, answered or closed, so the table
can tell you how a survey is doing:

```sql
select survey_id,
       count(*) filter (where outcome = 'shown')                            as shown,
       count(*) filter (where outcome = 'answered' and answer_text is null) as answered,
       count(*) filter (where outcome = 'dismissed')                        as dismissed
from pollbear_responses
group by survey_id;
```

Shown, minus answered and dismissed, is how often a card was ignored, or
taken away by the app before anyone got to it. (A typed follow-up is a second
`answered` row for the same card, which is why the count leaves those out.)

An answer fills one of three columns: `choice_index` (with `choice_label`),
`score`, or `answer_text` for a follow-up, whose row has the question id
`q2`.

```sql
-- The average of each score.
select survey_id, round(avg(score), 1) as average, count(*) as answers
from pollbear_responses
where score is not null
group by survey_id;

-- What people typed, newest first.
select occurred_at, survey_id, answer_text
from pollbear_responses
where answer_text is not null
order by occurred_at desc;
```

Two things that catch people out:

- **Run `setup.sql` again after updating PollBear.** A table made before
  scores and typed answers existed refuses those rows. PollBear drops a row
  that is refused and tells `on_error`; it does not keep retrying it.
- **Typed answers are free text.** People write whatever they like there,
  sometimes about themselves, so treat `answer_text` as personal data.

- **Offline is fine.** Each row is written to a small queue on disk and
  sent from a background thread. An answer given offline, or just before the
  app quits, goes out the next time there is a connection.
- **The key is safe to ship.** Anyone can read a key out of a desktop app, so
  the table accepts new rows from it and nothing else: no reading, changing
  or deleting.
- **No extra libraries.** Requests go through the operating system's own
  networking (`NSURLSession`, WinHTTP), so the machine's proxy settings and
  certificates apply.
- **What is sent:** the survey and question ids, the answer (a choice, a
  score, or the words typed), the time, your app's id and version, the
  platform, and a random install id made on first run. That is the whole row.

One limit to know about: because the key is public, anyone who extracts it
can add junk rows. The table's constraints reject malformed ones, but
PollBear does not rate-limit.

---

[Back to the README](../README.md)

-- PollBear: where what happens to each card goes, in your own Supabase
-- project.
--
-- Run this in the project's SQL editor. It creates one table that the app
-- can add rows to and do nothing else with. It is safe to run again, and
-- worth running again whenever you update PollBear: on a table made by an
-- earlier version of this file, it adds the columns and rules that came
-- since and leaves the rows alone.
--
-- Why "add rows and nothing else" matters: a desktop app ships to your
-- users, so the publishable key inside it can be read by anyone. With this
-- setup, someone holding the key can add rows. They cannot read, change or
-- delete a single one.
--
-- You read the rows yourself from the dashboard, or from your own backend
-- with a secret key.

create table if not exists public.pollbear_responses (
  -- Chosen by the app, so a row that is sent twice is stored once.
  id            uuid primary key,
  survey_id     text not null check (char_length(survey_id) between 1 and 200),
  -- 'shown' when a card goes up, then 'answered' or 'dismissed' if the
  -- person does either. A card that was shown and nothing else was ignored.
  outcome       text not null,
  -- Only an answer has a question, and exactly one of the three kinds of
  -- answer: a choice (its position and its words), a score, or text that
  -- the person typed.
  question_id   text check (char_length(question_id) between 1 and 200),
  choice_index  integer check (choice_index between 0 and 1000),
  choice_label  text check (char_length(choice_label) <= 500),
  score         integer,
  answer_text   text,
  -- When it happened, by the person's own clock.
  occurred_at   timestamptz not null,
  app_id        text not null check (char_length(app_id) between 1 and 200),
  app_version   text not null check (char_length(app_version) <= 100),
  -- Random, made once per install, tied to nothing else.
  install_id    uuid not null,
  platform      text not null check (char_length(platform) <= 50),
  sdk_version   text not null check (char_length(sdk_version) <= 50),
  -- When the row reached the database.
  received_at   timestamptz not null default now()
);

-- A table made before scores and typed answers existed gets their columns.
alter table public.pollbear_responses
  add column if not exists score        integer,
  add column if not exists answer_text  text;

-- What an outcome may be, and which fields go with it. These rules are set
-- here, not inside the table above, so that running this file again
-- replaces the ones an earlier version made. (The first name dropped is the
-- one the database gave a rule when it was written inside the table, and
-- the third is the rule from when a choice was the only kind of answer.)
alter table public.pollbear_responses
  drop constraint if exists pollbear_responses_outcome_check,
  drop constraint if exists pollbear_outcome_is_known,
  drop constraint if exists pollbear_answered_has_a_choice,
  drop constraint if exists pollbear_answered_has_one_answer,
  drop constraint if exists pollbear_score_in_range,
  drop constraint if exists pollbear_answer_text_length,
  add constraint pollbear_outcome_is_known
    check (outcome in ('shown', 'answered', 'dismissed')),
  add constraint pollbear_score_in_range
    check (score between 0 and 1000),
  add constraint pollbear_answer_text_length
    check (char_length(answer_text) between 1 and 2000),
  add constraint pollbear_answered_has_one_answer check (
    (outcome = 'answered'
      and question_id is not null
      and num_nonnulls(choice_index, score, answer_text) = 1
      and (choice_label is null or choice_index is not null))
    or (outcome <> 'answered'
      and num_nonnulls(choice_index, choice_label, score, answer_text) = 0)
  );

comment on table public.pollbear_responses is
  'What happened to each PollBear card: shown, answered or dismissed. Insert-only for the publishable key.';

create index if not exists pollbear_responses_survey_time
  on public.pollbear_responses (survey_id, occurred_at desc);

-- Row level security on, with exactly one policy: anyone may add a row.
-- There is no policy for reading, changing or deleting, so those are denied.
alter table public.pollbear_responses enable row level security;

drop policy if exists "apps can add responses" on public.pollbear_responses;
create policy "apps can add responses"
  on public.pollbear_responses
  for insert
  to anon
  with check (true);

-- Grants decide whether a role can reach the table at all. Older projects
-- grant everything to these roles automatically; newer ones grant nothing.
-- Either way, end up with insert for the app and nothing else.
revoke all on table public.pollbear_responses from anon, authenticated;
grant insert on table public.pollbear_responses to anon;

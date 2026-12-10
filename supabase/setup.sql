-- PollBear: where answers go in your own Supabase project.
--
-- Run this once in the project's SQL editor. It creates one table that the
-- app can add rows to and do nothing else with.
--
-- Why that matters: a desktop app ships to your users, so the publishable
-- key inside it can be read by anyone. With this setup, someone holding the
-- key can add rows. They cannot read, change or delete a single answer.
--
-- You read the answers yourself from the dashboard, or from your own
-- backend with a secret key.

create table if not exists public.pollbear_responses (
  -- Chosen by the app, so an answer that is sent twice is stored once.
  id            uuid primary key,
  survey_id     text not null check (char_length(survey_id) between 1 and 200),
  outcome       text not null check (outcome in ('answered', 'dismissed')),
  -- Null for a dismissal, which is about the whole card.
  question_id   text check (char_length(question_id) between 1 and 200),
  choice_index  integer check (choice_index between 0 and 1000),
  choice_label  text check (char_length(choice_label) <= 500),
  -- When the person answered, by their own clock.
  occurred_at   timestamptz not null,
  app_id        text not null check (char_length(app_id) between 1 and 200),
  app_version   text not null check (char_length(app_version) <= 100),
  -- Random, made once per install, tied to nothing else.
  install_id    uuid not null,
  platform      text not null check (char_length(platform) <= 50),
  sdk_version   text not null check (char_length(sdk_version) <= 50),
  -- When the row reached the database.
  received_at   timestamptz not null default now(),

  constraint pollbear_answered_has_a_choice check (
    (outcome = 'answered' and question_id is not null and choice_index is not null)
    or (outcome = 'dismissed' and choice_index is null and choice_label is null)
  )
);

comment on table public.pollbear_responses is
  'Answers and dismissals sent by the PollBear SDK. Insert-only for the publishable key.';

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

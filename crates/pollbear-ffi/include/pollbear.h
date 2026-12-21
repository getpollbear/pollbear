/* PollBear C interface.
 *
 * The attach functions must be called on the UI thread (the main thread on
 * macOS). Everything else may be called from any thread. Strings are
 * NUL-terminated UTF-8 and are copied before a function returns.
 *
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
#ifndef POLLBEAR_H
#define POLLBEAR_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* A card attached to one host window. */
typedef struct PollBearPanel PollBearPanel;

/* A question for a card. Make one with pollbear_survey_choice or
 * pollbear_survey_score, add to it if you like, hand it to pollbear_show or
 * pollbear_add_survey (both copy it), and release it with
 * pollbear_survey_free. */
typedef struct PollBearSurvey PollBearSurvey;

/* What happened to a card. */
enum {
    POLLBEAR_ANSWERED = 0,  /* a question was answered; see answer */
    POLLBEAR_DISMISSED = 1, /* the card was closed unanswered */
    POLLBEAR_SHOWN = 2,     /* a card went up */
};

/* Which kind of answer an event carries. */
enum {
    POLLBEAR_ANSWER_NONE = 0,   /* the event is not an answer */
    POLLBEAR_ANSWER_CHOICE = 1, /* an option was picked: index and label */
    POLLBEAR_ANSWER_SCORE = 2,  /* a number was picked: score */
    POLLBEAR_ANSWER_TEXT = 3,   /* words were typed into a follow-up: text */
};

/* An event, as the callback sees it. The strings are only valid during the
 * call. More fields may be added at the end, so read it through the pointer
 * you are given and do not keep a copy. */
typedef struct PollBearEvent {
    int32_t kind;            /* POLLBEAR_SHOWN, _ANSWERED or _DISMISSED */
    int32_t answer;          /* POLLBEAR_ANSWER_...; _NONE unless answered */
    const char *survey_id;
    /* An answer only: "q1" for the question and "q2" for its follow-up.
     * NULL otherwise. */
    const char *question_id;
    int32_t index;           /* a choice: which option, from 0. Otherwise -1 */
    int32_t score;           /* a score: the number picked. Otherwise -1 */
    const char *label;       /* a choice: the words on the option, or NULL */
    const char *text;        /* typed text, or NULL */
} PollBearEvent;

/* Called on the UI thread, and never from inside one of your own calls into
 * PollBear. Ignore kinds of event and of answer that you do not know: more
 * may be added. */
typedef void (*PollBearCallback)(const PollBearEvent *event, void *context);

/* Attach to the window that contains ns_view (an NSView *). NULL on failure. */
PollBearPanel *pollbear_attach_ns_view(void *ns_view);

/* Attach to a top-level window given its HWND. NULL on failure. */
PollBearPanel *pollbear_attach_hwnd(void *hwnd);

/* Say which app this is. app_id names it (a reverse-DNS id works well) and
 * app_version is stored with every answer. From here on PollBear remembers
 * across runs what has happened and what it has asked. Call it once, right
 * after attaching.
 *
 * storage_dir is the folder PollBear keeps its files in. Pass NULL for
 * <the user's app data folder>/<app_id>/pollbear.
 *
 * Returns false if the folder cannot be used. Then no rule asks anything
 * (asking again on every run would be worse than not asking); pollbear_show
 * still works. */
bool pollbear_set_app(PollBearPanel *panel,
                      const char *app_id,
                      const char *app_version,
                      const char *storage_dir);

/* Call callback whenever a card is shown, answered or dismissed. Each call
 * adds a listener. context is passed back untouched and must outlive the
 * panel. */
void pollbear_on_event(PollBearPanel *panel, PollBearCallback callback, void *context);

/* ---- Questions ---------------------------------------------------------- */

/* A question with one-click answers. Up to four short ones sit side by
 * side; more, or longer ones, are stacked one under another (eight at most).
 * survey_id is your own stable name for the question; results are grouped
 * by it. NULL if survey_id or question is NULL. */
PollBearSurvey *pollbear_survey_choice(const char *survey_id,
                                       const char *question,
                                       const char *const *options,
                                       size_t option_count);

/* A question answered by picking a number from min to max: 0 to 10, or 1 to
 * 5. A range of more than eleven numbers is cut short at the top. NULL if
 * survey_id or question is NULL. */
PollBearSurvey *pollbear_survey_score(const char *survey_id,
                                      const char *question,
                                      uint32_t min,
                                      uint32_t max);

/* Put words under the two ends of a score: "Not likely" and "Very likely".
 * Either may be NULL for none. */
void pollbear_survey_set_score_labels(PollBearSurvey *survey,
                                      const char *low,
                                      const char *high);

/* Ask one more thing, answered in a few typed words, once the question is
 * answered. The card swaps its buttons for a small text box, which takes the
 * keyboard only when the person puts it there, by a click or with a screen
 * reader, and gives it back when they send or skip. placeholder is shown in
 * the box until something is typed and may be NULL. A NULL question takes
 * the follow-up away again.
 *
 * The first answer is reported as soon as it is given, and what is typed
 * arrives as a second POLLBEAR_ANSWERED event with question_id "q2". */
void pollbear_survey_set_follow_up(PollBearSurvey *survey,
                                   const char *question,
                                   const char *placeholder);

/* The follow-up comes after any answer, unless one of these is called after
 * pollbear_survey_set_follow_up. The last call wins.
 *
 * Only after one of these options was picked, by position, from 0: */
void pollbear_survey_follow_up_after_choices(PollBearSurvey *survey,
                                             const uint32_t *indexes,
                                             size_t count);
/* Only after a score of this or less: */
void pollbear_survey_follow_up_after_score_at_most(PollBearSurvey *survey, uint32_t score);
/* Only after a score of this or more: */
void pollbear_survey_follow_up_after_score_at_least(PollBearSurvey *survey, uint32_t score);

/* Release a survey. Cards and rules it was handed to keep their own copy. */
void pollbear_survey_free(PollBearSurvey *survey);

/* Show survey on a card now. No rule or limit is consulted, but the card
 * counts towards the gap between cards. */
void pollbear_show(PollBearPanel *panel, const PollBearSurvey *survey);

/* ---- Letting PollBear pick the moment ---------------------------------- */

/* When a survey may be asked on its own. Every field may be left at zero,
 * which means: from the first time the event happens, straight away, every
 * time it is allowed, and once per install. */
typedef struct PollBearRule {
    /* Not before the event has happened this many times, counted across
     * runs. 0 and 1 both mean the first time. */
    uint32_t from_nth;
    /* Not until PollBear has been part of this install for this long. */
    uint64_t installed_for_seconds;
    /* Wait this long after the event before the card appears. */
    uint64_t delay_ms;
    /* Ask only some of the time: a probability between 0 and 1. Anything
     * else, zero included, means always. */
    double chance;
    /* Let the survey come back this long after it was last shown. 0 means it
     * is asked once per install. */
    uint64_t again_after_seconds;
    /* With again_after_seconds: only come back if it was never answered. */
    bool again_only_if_unanswered;
} PollBearRule;

/* Add survey as one that PollBear asks on its own: when event is tracked and
 * rule allows it. rule may be NULL for the defaults. A survey whose id is
 * already known is replaced. */
void pollbear_add_survey(PollBearPanel *panel,
                         const PollBearSurvey *survey,
                         const char *event,
                         const PollBearRule *rule);

/* Say that something just happened in the app, by a name of your own.
 * PollBear counts it and asks a survey that was waiting for it, if this is a
 * good moment. One event asks at most one survey. To see why a card did or
 * did not appear, set the POLLBEAR_DEBUG environment variable. */
void pollbear_track(PollBearPanel *panel, const char *event);

/* Say whether this is a bad moment for a card: during a recording, say.
 * Going quiet takes down the card that is up. While quiet no rule asks
 * anything; events are still counted, but nothing is saved up to be asked
 * afterwards. pollbear_show still shows a card while quiet. */
void pollbear_set_quiet(PollBearPanel *panel, bool quiet);

/* Set the least time between two cards, whichever surveys they are. It is a
 * week unless changed. */
void pollbear_set_gap(PollBearPanel *panel, uint64_t seconds);

/* Forget every count and everything that has been asked, as on a new
 * install. */
void pollbear_forget(PollBearPanel *panel);

/* Whether a card is up right now. */
bool pollbear_is_visible(PollBearPanel *panel);

/* ---- The card's own words ---------------------------------------------- */

/* A card supplies five words itself: the Skip and Send of a follow-up, the
 * thank-you, and what a screen reader calls the card and its close button.
 * They are in English until you say otherwise. PollBear does not go by the
 * computer's language: the question is yours, and only you know what
 * language you wrote it in.
 *
 * This puts them in a language that comes built in, named the way operating
 * systems name it: "de", "pt-BR", "zh-Hant". It returns false, and changes
 * nothing, if that language does not come built in. A card that is up
 * changes at once. */
bool pollbear_set_language(PollBearPanel *panel, const char *tag);

/* Replace any of the five with words of your own. NULL or an empty string
 * leaves that word as it is. */
void pollbear_set_words(PollBearPanel *panel,
                        const char *survey,
                        const char *close,
                        const char *skip,
                        const char *send,
                        const char *thanks);

/* ---- Sending answers somewhere ----------------------------------------- */

/* Send a row to a table in a Supabase project each time a card is shown,
 * answered or dismissed. Create the table first with supabase/setup.sql.
 * Rows are queued on disk and sent in the background, so an answer given
 * offline goes out later. Call pollbear_set_app first. Returns false if the
 * queue could not be set up, or if project_url does not start with
 * https://. */
bool pollbear_send_to_supabase(PollBearPanel *panel,
                               const char *project_url,
                               const char *publishable_key);

/* The same, as a JSON POST to any URL that starts with https://. Plain http
 * is taken for this machine alone (localhost, 127.0.0.1), which is how a
 * server is tried out, and this returns false for any other address. A
 * redirect is not followed: the row is dropped, and standard error says
 * so. */
bool pollbear_send_to_webhook(PollBearPanel *panel, const char *url);

/* The same JSON POST, with headers of your own added to every request: a key
 * the server asks for, say. header_names and header_values each hold
 * header_count strings, and a name goes with the value at the same place.
 * This also returns false, and sends nothing, if header_count is not zero
 * and either array, or a string in one, is NULL.
 *
 * A header is part of where the rows go, as the URL is. Rows that could not
 * be sent wait on disk for a later run that sends to the same place, so give
 * a header the same value every time the app runs. */
bool pollbear_send_to_webhook_with_headers(PollBearPanel *panel,
                                           const char *url,
                                           const char *const *header_names,
                                           const char *const *header_values,
                                           size_t header_count);

/* ------------------------------------------------------------------------ */

/* Take the card away. */
void pollbear_hide(PollBearPanel *panel);

/* Remove the card and release the handle. */
void pollbear_free(PollBearPanel *panel);

#ifdef POLLBEAR_SELFTEST
/* Only in libraries built with the selftest feature. True when the
 * POLLBEAR_SELFTEST environment variable is set; the runner prints a JSON
 * report and exits the process. */
bool pollbear_selftest_requested(void);
void pollbear_run_selftest(PollBearPanel *panel, const char *host);
#endif

#ifdef __cplusplus
}
#endif

#endif /* POLLBEAR_H */

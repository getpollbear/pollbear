/* PollBear C interface.
 *
 * The attach functions must be called on the UI thread (the main thread on
 * macOS). Everything else may be called from any thread. Strings are
 * NUL-terminated UTF-8 and are copied before a function returns.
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

enum {
    POLLBEAR_ANSWERED = 0,  /* index is the option that was picked */
    POLLBEAR_DISMISSED = 1, /* the card was closed unanswered; index is -1 */
    POLLBEAR_SHOWN = 2,     /* a card went up; index is -1 */
};

/* Called on the UI thread, and never from inside one of your own calls into
 * PollBear. survey_id is only valid during the call. Ignore event values you
 * do not know: more may be added. */
typedef void (*PollBearCallback)(int32_t event,
                                 const char *survey_id,
                                 int32_t index,
                                 void *context);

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

/* Show a card now, with a row of one-click answers. survey_id is your own
 * stable name for the question; results are grouped by it. No rule or limit
 * is consulted, but the card counts towards the gap between cards. */
void pollbear_show(PollBearPanel *panel,
                   const char *survey_id,
                   const char *question,
                   const char *const *options,
                   size_t option_count);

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

/* Add a survey that PollBear asks on its own: when event is tracked and rule
 * allows it. rule may be NULL for the defaults. A survey whose id is already
 * known is replaced. */
void pollbear_add_survey(PollBearPanel *panel,
                         const char *survey_id,
                         const char *question,
                         const char *const *options,
                         size_t option_count,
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

/* ---- Sending answers somewhere ----------------------------------------- */

/* Send a row to a table in a Supabase project each time a card is shown,
 * answered or dismissed. Create the table first with supabase/setup.sql.
 * Rows are queued on disk and sent in the background, so an answer given
 * offline goes out later. Call pollbear_set_app first. Returns false if the
 * queue could not be set up. */
bool pollbear_send_to_supabase(PollBearPanel *panel,
                               const char *project_url,
                               const char *publishable_key);

/* The same, as a JSON POST to any URL. */
bool pollbear_send_to_webhook(PollBearPanel *panel, const char *url);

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

/* PollBear C interface.
 *
 * The attach functions must be called on the UI thread (the main thread on
 * macOS). Everything else may be called from any thread.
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
    POLLBEAR_DISMISSED = 1, /* index is -1 */
};

/* Called on the UI thread. survey_id is only valid during the call. */
typedef void (*PollBearCallback)(int32_t event,
                                 const char *survey_id,
                                 int32_t index,
                                 void *context);

/* Attach to the window that contains ns_view (an NSView *). NULL on failure. */
PollBearPanel *pollbear_attach_ns_view(void *ns_view);

/* Attach to a top-level window given its HWND. NULL on failure. */
PollBearPanel *pollbear_attach_hwnd(void *hwnd);

/* Call callback whenever someone answers or dismisses a card. Each call adds
 * a listener. context is passed back untouched and must outlive the panel. */
void pollbear_on_event(PollBearPanel *panel, PollBearCallback callback, void *context);

/* Show a card with a row of one-click answers. survey_id is your own stable
 * name for the question; results are grouped by it. Strings are
 * NUL-terminated UTF-8 and are copied before this returns. */
void pollbear_show(PollBearPanel *panel,
                   const char *survey_id,
                   const char *question,
                   const char *const *options,
                   size_t option_count);

/* Send every answer and dismissal to a table in a Supabase project. Create
 * the table first with supabase/setup.sql. app_id names your app and decides
 * where the queue lives on disk. Answers are queued on disk and sent in the
 * background, so one given offline goes out later. Returns false if the
 * queue could not be set up. */
bool pollbear_send_to_supabase(PollBearPanel *panel,
                               const char *project_url,
                               const char *publishable_key,
                               const char *app_id,
                               const char *app_version);

/* The same, as a JSON POST to any URL. */
bool pollbear_send_to_webhook(PollBearPanel *panel,
                              const char *url,
                              const char *app_id,
                              const char *app_version);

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

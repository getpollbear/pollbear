/* PollBear C interface (Phase 0 spike).
 *
 * Every function must be called on the UI thread (the main thread on macOS).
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

/* Called on the UI thread. */
typedef void (*PollBearCallback)(int32_t event, int32_t index, void *context);

/* Attach to the window that contains ns_view (an NSView *). NULL on failure. */
PollBearPanel *pollbear_attach_ns_view(void *ns_view);

/* Attach to a top-level window given its HWND. NULL on failure. */
PollBearPanel *pollbear_attach_hwnd(void *hwnd);

/* Show a card. Strings are NUL-terminated UTF-8 and are copied before this
 * returns. context is passed back to callback untouched. */
void pollbear_show(PollBearPanel *panel,
                   const char *question,
                   const char *const *options,
                   size_t option_count,
                   PollBearCallback callback,
                   void *context);

/* Take the card away. */
void pollbear_hide(PollBearPanel *panel);

/* Remove the card and release the handle. */
void pollbear_free(PollBearPanel *panel);

/* Spike self-test hooks: true when POLLBEAR_SELFTEST is set; the runner
 * prints a JSON report and exits the process. */
bool pollbear_selftest_requested(void);
void pollbear_run_selftest(PollBearPanel *panel, const char *host);

#ifdef __cplusplus
}
#endif

#endif /* POLLBEAR_H */

/*
 * zetty_client.h: the Zetty app's client library for zettyd.
 *
 * Messages cross as the protocol's own JSON (zetty-proto's Msg, tagged by
 * "type"). Every call that talks to a server blocks: never make one on the
 * main thread. Strings the library returns are freed with zc_string_free.
 * A NULL handle or string argument is an error, never a crash. Where a call
 * takes `char **error`, a failure stores a message there (free it) when the
 * slot is not NULL.
 */
#ifndef ZETTY_CLIENT_H
#define ZETTY_CLIENT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* A connection to one server; calls on it are serialized. */
typedef struct ZcConn ZcConn;

/* Connects to the server listening at `socket` (its zettyd.sock). */
ZcConn *zc_connect(const char *socket, const char *client, char **error);

/* One Msg as JSON in, the reply as JSON out (an error reply is a reply).
 * NULL when no reply came: bad JSON, a lost connection, a timeout. */
char *zc_request(ZcConn *conn, const char *msg_json, char **error);

/* How long zc_request waits: `millis`, or 0 for no limit (default 65 s). */
bool zc_set_timeout(ZcConn *conn, uint64_t millis);

void zc_close(ZcConn *conn);

/* {"min":…,"max":…,"version":"…"}: the protocol versions spoken. */
char *zc_protocol(void);

void zc_string_free(char *s);

/* A subscription or an attached session. Its callback runs on the
 * stream's own thread, never the caller's: kind 0 is a control Msg as
 * JSON, 1 output bytes, 2 the end (why, possibly empty; always the last).
 * `ctx` must stay valid until zc_stream_close returns. */
typedef struct ZcStream ZcStream;
typedef void (*zc_on_event)(void *ctx, uint8_t kind, const uint8_t *bytes, size_t len);

/* The server's workspace: the current WorkspaceChanged, then every change. */
ZcStream *zc_subscribe(const char *socket, const char *client, zc_on_event on,
                       void *ctx, char **error);

/* A pane session at cols x rows, through its holder directly (a server
 * restart does not cut it): Attached, then output; Exited, then the end. */
ZcStream *zc_attach(const char *socket, const char *client, const char *session,
                    uint16_t cols, uint16_t rows, zc_on_event on, void *ctx,
                    char **error);

/* False once the stream has ended or been closed. */
bool zc_stream_input(ZcStream *stream, const uint8_t *bytes, size_t len);
bool zc_stream_resize(ZcStream *stream, uint16_t cols, uint16_t rows);

/* Once it returns, the callback never runs again. Called from inside the
 * callback it returns at once, and that call is the last. A close is not
 * an end: no kind 2 follows it. */
void zc_stream_close(ZcStream *stream);

#ifdef __cplusplus
}
#endif

#endif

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

#ifdef __cplusplus
}
#endif

#endif

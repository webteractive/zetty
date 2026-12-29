/*
 * zetty_client.h: the Zetty app's client library for zettyd.
 *
 * Messages cross as the protocol's own JSON (zetty-proto's Msg, tagged by
 * "type"). Every call that talks to a server blocks: never make one on the
 * main thread. Strings the library returns are freed with zc_string_free.
 * A NULL handle or string argument is an error, never a crash. Where a call
 * takes `char **error`, a failure stores a message there (free it) when the
 * slot is not NULL. A write to a server that has gone is an error, never
 * SIGPIPE: the host need not ignore the signal.
 *
 * Threads:
 *  - zc_request calls on one connection are serialized; zc_conn_interrupt
 *    and zc_stream_interrupt are safe at any time from any thread and
 *    never block.
 *  - zc_stream_input and zc_stream_resize may run alongside each other and
 *    the stream's callback. They can block while the session is not
 *    reading (10 s per write at most): keep them off the main thread.
 *  - zc_close and zc_stream_close free the handle: call each once, after
 *    every other call on that handle has returned. To unblock a call stuck
 *    in another thread first, interrupt the handle.
 *  - zc_stream_close waits for a running callback to return. A callback
 *    must therefore never wait (e.g. a synchronous hop to the main thread)
 *    on a thread that may close its stream.
 *  - The agent core (zcore_*) calls its host and event callbacks on core
 *    threads, any of them at any time until zcore_close returns, never
 *    re-entrantly for one event. zcore_call blocks while the core asks the
 *    host: keep it off the main thread, and a host callback must never
 *    wait on a thread that is inside zcore_call or zcore_close.
 *    zcore_close waits for every callback running and every answer
 *    zcore_call_async owes; none runs after it returns.
 *  - The config core shares the zcore handle. Its pure requests (describe,
 *    report_config, resolve_project, report_project, plan_project_edit,
 *    home_path_value, capture_layout, sanitize_env) may be called from any
 *    thread, including main: no I/O and no lock. Its other requests read
 *    and write files: keep them off the main thread. A host request of
 *    type "window" ({"type":"window","ask":N,"request":{...}}) is answered
 *    {"type":"shown"} at once, and the person's answer is sent later as a
 *    window_answer request with the same ask; zcore_close declines any ask
 *    still waiting.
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

/* zc_connect bounded by `timeout_ms`: the hello and, until zc_set_timeout
 * says otherwise, every request (0: the defaults). A server that refuses
 * the hello for its protocol sets `*theirs` (if not NULL) to the newest
 * version it speaks. */
ZcConn *zc_connect_within(const char *socket, const char *client,
                          uint32_t timeout_ms, uint16_t *theirs, char **error);

/* One Msg as JSON in, the reply as JSON out (an error reply is a reply).
 * NULL when no reply came: bad JSON or a type this library does not know
 * (never sent), a lost connection, a timeout, an interrupt. Replies carry no request id, so after a timeout or an
 * interrupt the connection is dead: every later call says to reconnect. */
char *zc_request(ZcConn *conn, const char *msg_json, char **error);

/* The next message after a zc_request whose answer comes in several (a
 * move's move_progress, then move_sent), as JSON. NULL for a lost
 * connection, a timeout (zc_set_timeout bounds each wait) or an interrupt;
 * the connection is then dead. */
char *zc_next(ZcConn *conn, char **error);

/* How long zc_request waits: `millis`, or 0 for no limit (default 65 s).
 * False for a dead connection. */
bool zc_set_timeout(ZcConn *conn, uint64_t millis);

/* Ends the connection without freeing it: a zc_request blocked in another
 * thread returns NULL at once. */
bool zc_conn_interrupt(ZcConn *conn);

/* Other Macs caller `id` (an app_incoming frame from zc_app_link_next),
 * taken from the server at `socket` over a new connection that then carries
 * the caller's bytes both ways: its descriptor, owned by the caller from
 * now on. -1 with *error saying why (already taken, gone, or past the
 * server's window). */
int zc_take_incoming(const char *socket, const char *client, uint64_t id, char **error);

/* Another Mac's app (`peer`, a name or address from Peers), through the
 * server at `socket`: it dials the peer's Other Macs port and hands over the
 * connection, which then speaks the app's protocol: its descriptor, owned by
 * the caller from now on. `timeout_ms` bounds the dial (0: the default). -1
 * with *error naming the peer when it cannot be reached. */
int zc_dial_app(const char *socket, const char *client, const char *peer, uint32_t timeout_ms, char **error);

/* Another server on the tailnet (`peer`, a name or address from Peers),
 * through the server at `socket`, which dials it (only peers it admits);
 * then this client says hello to the peer. `timeout_ms` bounds the hello
 * and each request (0: the defaults); the dial gets at least 15 s, past the
 * server's own. NULL with *error naming the peer when it cannot be reached;
 * when it speaks another protocol, *theirs (if not NULL) is the newest
 * version it speaks, else it is left alone. */
ZcConn *zc_connect_peer(const char *socket, const char *client, const char *peer,
                        uint32_t timeout_ms, uint16_t *theirs, char **error);

/* A server over SSH: runs `ssh -T -o BatchMode=yes -- <host> … zettyd relay`
 * (never prompting; `host` is a name or user@name, resolved with the
 * user's ssh config) and says hello through it; `timeout_ms` as for
 * zc_connect_peer, with 10 s more on the hello for ssh to connect and log
 * in. The connection owns that
 * ssh and ends it on zc_close. NULL with *error naming the host when it
 * cannot be reached; *theirs as for zc_connect_peer. */
ZcConn *zc_connect_ssh(const char *host, const char *client, uint32_t timeout_ms,
                       uint16_t *theirs, char **error);

void zc_close(ZcConn *conn);

/* {"min":…,"max":…,"version":"…"}: the protocol versions spoken. */
char *zc_protocol(void);

void zc_string_free(char *s);

/* A subscription or an attached session. Its callback runs on the
 * stream's own thread, never the caller's: kind 0 is a control Msg as
 * JSON, 1 output bytes, 2 the end (why, possibly empty; always the last).
 * `bytes` is valid only during the call and is not NUL-terminated. The
 * first event can arrive before zc_subscribe / zc_attach has returned the
 * handle. The callback must not unwind (no C++ throw, Objective-C
 * exception or longjmp out of it). `ctx` must stay valid until
 * zc_stream_close returns. */
typedef struct ZcStream ZcStream;
typedef void (*zc_on_event)(void *ctx, uint8_t kind, const uint8_t *bytes, size_t len);

/* The server's workspace: the current WorkspaceChanged, then every change. */
ZcStream *zc_subscribe(const char *socket, const char *client, zc_on_event on,
                       void *ctx, char **error);

/* A pane session at cols x rows, through its holder directly (a server
 * restart does not cut it): Attached, then output; Exited, then the end.
 * `shown`: the view is on screen (zc_stream_visibility). */
ZcStream *zc_attach(const char *socket, const char *client, const char *session,
                    uint16_t cols, uint16_t rows, bool shown, zc_on_event on,
                    void *ctx, char **error);

/* Types `len` bytes into a pane session without attaching (its size is
 * kept): one write to its holder directly (holders/<session>.sock beside
 * `socket`), so it works while zettyd restarts. `timeout_ms` bounds the
 * connect and the write, 0 for the default. False with *error set on
 * failure. */
bool zc_send(const char *socket, const char *client, const char *session,
             const uint8_t *bytes, size_t len, uint32_t timeout_ms,
             char **error);

/* Ends a pane session through its holder directly (holders/<session>.sock
 * beside `socket`): its program is hung up, then killed after a grace.
 * Needs no zettyd, so it works while the server is off or restarting.
 * `timeout_ms` bounds the connect and the write, 0 for the default. False
 * with *error set on failure. */
bool zc_kill(const char *socket, const char *client, const char *session,
             uint32_t timeout_ms, char **error);

/* For an attached session; false on a subscription, and once the stream
 * has ended or been closed. A write that fails (its 10 s timeout) ends the
 * stream too, as part of the frame may have gone: the end is delivered. */
bool zc_stream_input(ZcStream *stream, const uint8_t *bytes, size_t len);
bool zc_stream_resize(ZcStream *stream, uint16_t cols, uint16_t rows);
/* Whether the view is on screen: the session takes the smallest size among
 * the views shown. Only for a holder whose `attached` said "shared": an
 * older one answers with an error event, which ends nothing. */
bool zc_stream_visibility(ZcStream *stream, bool shown);

/* Stops a stream without freeing it: a zc_stream_input blocked in another
 * thread returns false at once; no end (kind 2) follows; a callback already
 * running may finish. */
bool zc_stream_interrupt(ZcStream *stream);

/* Once it returns, the callback never runs again. Called from inside the
 * callback it returns at once, and that call is the last. A close is not
 * an end: no kind 2 follows it. */
void zc_stream_close(ZcStream *stream);

/* The app link: this machine's Zetty app attaches (one at a time) and is
 * sent the window verbs any client asks the server for. NULL with *error
 * when the server is not there or another app is attached. */
typedef struct ZcAppLink ZcAppLink;
ZcAppLink *zc_app_link_open(const char *socket, const char *client, char **error);
/* zc_app_link_open, first claiming `token` on the link: what the server
 * keeps for that client (the app's scratch panes) ends a grace period after
 * the link closes. A NULL token claims nothing. */
ZcAppLink *zc_app_link_open_owner(const char *socket, const char *client, const char *token,
                                  char **error);

/* Blocks for the next call: {"type":"app_call","id","verb","args","origin"},
 * or the next Other Macs caller: {"type":"app_incoming","id","address",
 * "peer"}, taken with zc_take_incoming. NULL with *error once the link has
 * ended (the server went, or zc_app_link_interrupt). */
char *zc_app_link_next(ZcAppLink *link, char **error);

/* Answers call `id` with what the verb printed, or with `error_text` (NULL
 * for none) why it failed and `status` the app's exit status (0 for none;
 * 2, a usage error, reaches the caller as one). May run alongside
 * zc_app_link_next. False once the link has ended, or when the reply could
 * not go out within 5 s (a server that stopped reading), which ends it. */
bool zc_app_link_reply(ZcAppLink *link, uint64_t id, const char *output,
                       const char *error_text, int32_t status);

/* Ends the link without freeing it: a blocked zc_app_link_next returns NULL
 * at once. Never blocks. */
bool zc_app_link_interrupt(ZcAppLink *link);

/* Frees the link; call once nothing is inside zc_app_link_next. */
void zc_app_link_close(ZcAppLink *link);

/* The agent core, run in the app for its zmx panes. Requests, replies,
 * events and the host's messages are JSON tagged by "type"
 * (zetty-agent-core's bridge.rs; a sample of each in its samples/). */
typedef struct ZcCore ZcCore;

/* The host answers one HostRequest (JSON) with a HostReply (JSON) it
 * allocated with malloc, or NULL when it cannot; the library frees it. */
typedef char *(*zcore_host_call)(void *ctx, const char *request_json);

/* One CoreEvent (JSON), valid only during the call. */
typedef void (*zcore_on_event)(void *ctx, const char *event_json);

/* One reply (JSON), or `error` (reply NULL) when the request could not be
 * read; both valid only during the call. */
typedef void (*zcore_on_reply)(void *ctx, const char *reply_json, const char *error);

/* Opens the core with a CoreConfig (JSON: home, handoffs_dir,
 * transfers_dir, app_accounts, server_accounts, and optionally config_file
 * and app_support, else the usual places). `host` is required, `on_event`
 * may be NULL. NULL with *error on failure. */
ZcCore *zcore_open(const char *config_json, zcore_host_call host,
                   zcore_on_event on_event, void *ctx, char **error);

/* Answers a CoreRequest with a CoreReply, or a ConfigRequest with a
 * ConfigReply (zetty-config's bridge.rs and samples/); free it. Blocks
 * briefly while the core asks the host or reads files: never on the main
 * thread, except a pure config request (above). NULL with *error when the
 * request cannot be read. */
char *zcore_call(ZcCore *core, const char *request_json, char **error);

/* Answers on a core thread: `done` runs once, before zcore_close returns.
 * False (and `done` never runs) when the arguments are not usable. */
bool zcore_call_async(ZcCore *core, const char *request_json,
                      zcore_on_reply done, void *done_ctx);

/* Stops the core's jobs and frees it: once, after every other call on it
 * returned. Waits for running callbacks and owed answers. */
void zcore_close(ZcCore *core);

#ifdef __cplusplus
}
#endif

#endif

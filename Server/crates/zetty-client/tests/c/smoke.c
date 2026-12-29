/* The header, from C: connect, ask, attach a session, type, read, close. */
#include "zetty_client.h"

#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static char seen[65536];
static size_t used;

static void on_event(void *ctx, uint8_t kind, const uint8_t *bytes, size_t len) {
    (void)ctx;
    if (kind != 1) return;
    pthread_mutex_lock(&lock);
    if (len > sizeof seen - 1 - used) len = sizeof seen - 1 - used;
    memcpy(seen + used, bytes, len);
    used += len;
    seen[used] = 0;
    pthread_mutex_unlock(&lock);
}

static char *no_host(void *ctx, const char *request_json) {
    (void)ctx;
    (void)request_json;
    return NULL;
}

static int fail(const char *what, char *error) {
    fprintf(stderr, "smoke: %s: %s\n", what, error ? error : "(no error)");
    zc_string_free(error);
    return 1;
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    char *error = NULL;
    ZcConn *conn = zc_connect(argv[1], "smoke", &error);
    if (!conn) return fail("connect", error);

    char *reply = zc_request(conn, "{\"type\":\"list\"}", &error);
    if (!reply) return fail("list", error);
    if (!strstr(reply, "\"sessions\"")) return fail("list reply", reply);
    zc_string_free(reply);

    reply = zc_request(conn,
        "{\"type\":\"create\",\"name\":\"from-c\",\"cwd\":\"/tmp\",\"command\":[\"/bin/sh\"],"
        "\"env\":[],\"cols\":80,\"rows\":24}", &error);
    if (!reply) return fail("create", error);
    zc_string_free(reply);
    zc_close(conn);

    ZcStream *s = zc_attach(argv[1], "smoke", "from-c", 80, 24, true, on_event, NULL, &error);
    if (!s) return fail("attach", error);
    const char *line = "echo hi-fr''om-c\r";
    if (!zc_send(argv[1], "smoke", "from-c", (const uint8_t *)line, strlen(line), 5000, &error))
        return fail("send", error);
    int found = 0;
    for (int i = 0; i < 100 && !found; i++) {
        usleep(100000);
        pthread_mutex_lock(&lock);
        found = strstr(seen, "hi-from-c") != NULL;
        pthread_mutex_unlock(&lock);
    }
    zc_stream_close(s);
    if (!found) return fail("output", NULL);

    /* The agent core: opened over a host that knows nothing, asked once. */
    char config[1024];
    snprintf(config, sizeof config,
        "{\"home\":\"/tmp\",\"handoffs_dir\":\"/tmp/zcore-smoke/h\","
        "\"transfers_dir\":\"/tmp/zcore-smoke/t\","
        "\"app_accounts\":\"/tmp/zcore-smoke/a.json\","
        "\"server_accounts\":\"/tmp/zcore-smoke/s.json\"}");
    ZcCore *core = zcore_open(config, no_host, NULL, NULL, &error);
    if (!core) return fail("zcore_open", error);
    reply = zcore_call(core, "{\"type\":\"targets\"}", &error);
    if (!reply) return fail("zcore_call", error);
    if (!strstr(reply, "\"targets\"")) return fail("zcore reply", reply);
    zc_string_free(reply);
    /* The config core rides on the same handle: a pure call. */
    reply = zcore_call(core, "{\"type\":\"describe\"}", &error);
    if (!reply) return fail("zcore_call describe", error);
    if (!strstr(reply, "\"descriptors\"")) return fail("zcore describe reply", reply);
    zc_string_free(reply);
    zcore_close(core);

    char *p = zc_protocol();
    printf("ok %s\n", p);
    zc_string_free(p);
    return 0;
}

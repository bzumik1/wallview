#include <gio/gunixsocketaddress.h>
#include <glib-unix.h>
#include <glib/gstdio.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <wpe/webkit.h>
#include <wpe/wpe-platform.h>

#define RELOAD_DELAY_SECONDS 2
#define HEARTBEAT_DIRECTORY "/run/wallview"
#define HEARTBEAT_FILE HEARTBEAT_DIRECTORY "/browser.alive"
#define HEARTBEAT_SECONDS 10
#define UNRESPONSIVE_SECONDS 30
#define AGENT_SOCKET "/run/wallview/agent/agent.sock"
#define AGENT_RETRY_FIRST_SECONDS 1
#define AGENT_RETRY_LAST_SECONDS 30
#define AGENT_MAX_LINE 16384
#define ENGINE_NAME "webkit"
#define AUTHORIZE_PATH "/auth/authorize"
#define HAND_OVER_PATH "/api/wallview/pair"

typedef struct {
    GMainLoop *loop;
    WebKitWebView *view;
    gchar *uri;
    guint unresponsive_timer;
    GSocketConnection *agent;
    GDataInputStream *agent_input;
    GCancellable *agent_cancellable;
    guint agent_retry_seconds;
    const gchar *page_class;
    gchar *page_origin;
    gboolean load_failed;
    gchar *error_page_uri;
    gboolean showing_error_page;
    gint64 agent_connected_at;
} Browser;

static void agent_connect(Browser *browser);

static gboolean
is_web_uri(const gchar *uri)
{
    return uri && (g_str_has_prefix(uri, "http://") || g_str_has_prefix(uri, "https://"));
}

static gboolean
is_single_word(const gchar *text)
{
    for (; *text; text++)
        if ((guchar)*text <= ' ' || (guchar)*text == 0x7f)
            return FALSE;
    return TRUE;
}

static gchar *
without_fragment(const gchar *uri)
{
    const gchar *fragment = strchr(uri, '#');

    return fragment ? g_strndup(uri, fragment - uri) : g_strdup(uri);
}

static gchar *
reload_uri(Browser *browser)
{
    const gchar *current = webkit_web_view_get_uri(browser->view);

    return is_web_uri(current) ? without_fragment(current) : g_strdup(browser->uri);
}

static gchar *
origin_of(GUri *uri)
{
    const gchar *scheme = g_uri_get_scheme(uri);
    const gchar *host = g_uri_get_host(uri);
    gint port = g_uri_get_port(uri);
    gboolean default_port = port < 0 || (port == 80 && g_str_equal(scheme, "http")) || (port == 443 && g_str_equal(scheme, "https"));
    g_autofree gchar *lower_host = NULL;
    g_autofree gchar *bracketed = NULL;

    if (!host || !*host)
        return NULL;
    lower_host = g_ascii_strdown(host, -1);
    bracketed = strchr(lower_host, ':') ? g_strdup_printf("[%s]", lower_host) : g_strdup(lower_host);
    return default_port ? g_strdup_printf("%s://%s", scheme, bracketed) : g_strdup_printf("%s://%s:%d", scheme, bracketed, port);
}

static void
classify(Browser *browser, const gchar *address)
{
    g_autoptr(GUri) uri = is_web_uri(address) ? g_uri_parse(address, G_URI_FLAGS_ENCODED, NULL) : NULL;
    const gchar *path;

    g_clear_pointer(&browser->page_origin, g_free);
    if (!uri) {
        browser->page_class = "local";
        return;
    }
    browser->page_origin = origin_of(uri);
    path = g_uri_get_path(uri);
    if (g_str_equal(path, AUTHORIZE_PATH))
        browser->page_class = "authorize";
    else if (g_str_equal(path, HAND_OVER_PATH))
        browser->page_class = "hand-over";
    else
        browser->page_class = "dashboard";
}

static void
agent_disconnect(Browser *browser)
{
    if (!browser->agent)
        return;
    if (g_get_monotonic_time() - browser->agent_connected_at >= AGENT_RETRY_LAST_SECONDS * G_USEC_PER_SEC)
        browser->agent_retry_seconds = AGENT_RETRY_FIRST_SECONDS;
    g_cancellable_cancel(browser->agent_cancellable);
    g_clear_object(&browser->agent_cancellable);
    g_clear_object(&browser->agent_input);
    g_io_stream_close(G_IO_STREAM(browser->agent), NULL, NULL);
    g_clear_object(&browser->agent);
    agent_connect(browser);
}

static void
agent_send(Browser *browser, const gchar *line)
{
    g_autofree gchar *terminated = NULL;
    gsize length;

    if (!browser->agent)
        return;
    terminated = g_strconcat(line, "\n", NULL);
    length = strlen(terminated);
    if (g_socket_send_with_blocking(g_socket_connection_get_socket(browser->agent), terminated, length, FALSE, NULL, NULL) != (gssize)length)
        agent_disconnect(browser);
}

static void
agent_send_page(Browser *browser, const gchar *event)
{
    g_autofree gchar *line = g_strdup_printf("%s %s %s", event, browser->page_class, browser->page_origin ? browser->page_origin : "-");

    agent_send(browser, line);
}

static void
load(Browser *browser, const gchar *uri)
{
    g_clear_pointer(&browser->error_page_uri, g_free);
    webkit_web_view_load_uri(browser->view, uri);
}

static void
navigate(Browser *browser, const gchar *uri)
{
    if (is_web_uri(uri) && is_single_word(uri))
        load(browser, uri);
}

static gboolean
is_number(const gchar *text)
{
    if (!*text || strlen(text) > 20)
        return FALSE;
    for (; *text; text++)
        if (!g_ascii_isdigit(*text))
            return FALSE;
    return TRUE;
}

static void
agent_command(Browser *browser, const gchar *line)
{
    if (g_str_has_prefix(line, "navigate ")) {
        navigate(browser, line + strlen("navigate "));
    } else if (g_str_equal(line, "reload")) {
        g_autofree gchar *uri = reload_uri(browser);

        load(browser, uri);
    } else if (g_str_has_prefix(line, "ping ") && is_number(line + strlen("ping "))) {
        g_autofree gchar *pong = g_strdup_printf("pong %s", line + strlen("ping "));

        agent_send(browser, pong);
    }
}

static void
agent_line(GObject *source, GAsyncResult *result, gpointer user_data)
{
    Browser *browser = user_data;
    gsize length = 0;
    g_autoptr(GError) error = NULL;
    g_autofree gchar *line = g_data_input_stream_read_line_finish_utf8(G_DATA_INPUT_STREAM(source), result, &length, &error);

    if (g_error_matches(error, G_IO_ERROR, G_IO_ERROR_CANCELLED))
        return;
    if (!line || length > AGENT_MAX_LINE) {
        agent_disconnect(browser);
        return;
    }
    agent_command(browser, line);
    if (browser->agent_input)
        g_data_input_stream_read_line_async(browser->agent_input, G_PRIORITY_DEFAULT, browser->agent_cancellable, agent_line, browser);
}

static void
agent_connected(GObject *source, GAsyncResult *result, gpointer user_data)
{
    Browser *browser = user_data;
    g_autoptr(GError) error = NULL;
    GSocketConnection *connection = g_socket_client_connect_finish(G_SOCKET_CLIENT(source), result, &error);

    if (!connection) {
        if (!g_error_matches(error, G_IO_ERROR, G_IO_ERROR_CANCELLED)) {
            g_clear_object(&browser->agent_cancellable);
            agent_connect(browser);
        }
        return;
    }
    browser->agent = connection;
    browser->agent_connected_at = g_get_monotonic_time();
    browser->agent_input = g_data_input_stream_new(g_io_stream_get_input_stream(G_IO_STREAM(connection)));
    g_data_input_stream_set_newline_type(browser->agent_input, G_DATA_STREAM_NEWLINE_TYPE_LF);
    if (browser->page_class) {
        g_autofree gchar *hello = g_strdup_printf("hello %s %s %s", ENGINE_NAME, browser->page_class, browser->page_origin ? browser->page_origin : "-");

        agent_send(browser, hello);
    } else {
        agent_send(browser, "hello " ENGINE_NAME);
    }
    if (browser->agent_input)
        g_data_input_stream_read_line_async(browser->agent_input, G_PRIORITY_DEFAULT, browser->agent_cancellable, agent_line, browser);
}

static gboolean
agent_retry(gpointer user_data)
{
    Browser *browser = user_data;
    g_autoptr(GSocketClient) client = g_socket_client_new();
    g_autoptr(GSocketAddress) address = g_unix_socket_address_new(AGENT_SOCKET);

    browser->agent_cancellable = g_cancellable_new();
    g_socket_client_connect_async(client, G_SOCKET_CONNECTABLE(address), browser->agent_cancellable, agent_connected, browser);
    return G_SOURCE_REMOVE;
}

static void
agent_connect(Browser *browser)
{
    g_timeout_add_seconds(browser->agent_retry_seconds, agent_retry, browser);
    browser->agent_retry_seconds = CLAMP(browser->agent_retry_seconds * 2, AGENT_RETRY_FIRST_SECONDS, AGENT_RETRY_LAST_SECONDS);
}

static gboolean
quit(gpointer user_data)
{
    Browser *browser = user_data;

    g_main_loop_quit(browser->loop);
    return G_SOURCE_REMOVE;
}

static gboolean
reload(gpointer user_data)
{
    Browser *browser = user_data;

    load(browser, browser->uri);
    return G_SOURCE_REMOVE;
}

static gboolean
heartbeat(G_GNUC_UNUSED gpointer user_data)
{
    struct timespec now;
    g_autofree gchar *line = NULL;

    clock_gettime(CLOCK_BOOTTIME, &now);
    line = g_strdup_printf("%lld %d\n", (long long)now.tv_sec, (int)getpid());
    g_file_set_contents(HEARTBEAT_FILE, line, -1, NULL);
    return G_SOURCE_CONTINUE;
}

static gboolean
terminate_unresponsive(gpointer user_data)
{
    Browser *browser = user_data;

    browser->unresponsive_timer = 0;
    if (!webkit_web_view_get_is_web_process_responsive(browser->view)) {
        g_warning("Web process unresponsive for %d s, terminating it", UNRESPONSIVE_SECONDS);
        webkit_web_view_terminate_web_process(browser->view);
    }
    return G_SOURCE_REMOVE;
}

static void
responsiveness_changed(WebKitWebView *view, G_GNUC_UNUSED GParamSpec *pspec, gpointer user_data)
{
    Browser *browser = user_data;

    if (webkit_web_view_get_is_web_process_responsive(view))
        g_clear_handle_id(&browser->unresponsive_timer, g_source_remove);
    else if (!browser->unresponsive_timer)
        browser->unresponsive_timer = g_timeout_add_seconds(UNRESPONSIVE_SECONDS, terminate_unresponsive, browser);
}

static void
web_process_terminated(G_GNUC_UNUSED WebKitWebView *view, WebKitWebProcessTerminationReason reason, gpointer user_data)
{
    g_warning("Web process terminated (reason %d), reloading", reason);
    agent_send(user_data, "crashed");
    g_timeout_add_seconds(RELOAD_DELAY_SECONDS, reload, user_data);
}

static void
load_changed(WebKitWebView *view, WebKitLoadEvent event, gpointer user_data)
{
    Browser *browser = user_data;

    switch (event) {
    case WEBKIT_LOAD_STARTED:
        browser->showing_error_page = browser->error_page_uri && g_strcmp0(webkit_web_view_get_uri(view), browser->error_page_uri) == 0;
        g_clear_pointer(&browser->error_page_uri, g_free);
        if (browser->showing_error_page)
            break;
        browser->load_failed = FALSE;
        agent_send(browser, "navigation-started");
        break;
    case WEBKIT_LOAD_COMMITTED:
        if (!browser->showing_error_page)
            classify(browser, webkit_web_view_get_uri(view));
        break;
    case WEBKIT_LOAD_FINISHED:
        if (browser->showing_error_page) {
            browser->showing_error_page = FALSE;
            break;
        }
        if (!browser->page_class)
            break;
        agent_send_page(browser, "page-loaded");
        if (g_str_equal(browser->page_class, "authorize") && browser->page_origin) {
            g_autofree gchar *line = g_strdup_printf("authorize-seen %s", browser->page_origin);

            agent_send(browser, line);
        }
        break;
    default:
        break;
    }
}

static void
failed_class(Browser *browser, const gchar *address, const gchar *page_class)
{
    classify(browser, address);
    browser->page_class = page_class;
    browser->load_failed = TRUE;
}

static gboolean
load_failed(G_GNUC_UNUSED WebKitWebView *view, G_GNUC_UNUSED WebKitLoadEvent event, gchar *address, GError *error, gpointer user_data)
{
    Browser *browser = user_data;

    if (g_error_matches(error, WEBKIT_NETWORK_ERROR, WEBKIT_NETWORK_ERROR_CANCELLED) || g_error_matches(error, WEBKIT_POLICY_ERROR, WEBKIT_POLICY_ERROR_FRAME_LOAD_INTERRUPTED_BY_POLICY_CHANGE))
        return FALSE;
    if (!browser->load_failed)
        failed_class(browser, address, "error");
    g_free(browser->error_page_uri);
    browser->error_page_uri = g_strdup(address);
    return FALSE;
}

static gboolean
load_failed_with_tls_errors(G_GNUC_UNUSED WebKitWebView *view, gchar *address, G_GNUC_UNUSED GTlsCertificate *certificate, G_GNUC_UNUSED GTlsCertificateFlags errors, gpointer user_data)
{
    failed_class(user_data, address, "certificate-error");
    return FALSE;
}

static WebKitNetworkSession *
create_network_session(void)
{
    g_autofree gchar *data = g_build_filename(g_get_user_data_dir(), "wpe", NULL);
    g_autofree gchar *cache = g_build_filename(g_get_user_cache_dir(), "wpe", NULL);
    WebKitNetworkSession *session = webkit_network_session_new(data, cache);
    WebKitCookieManager *cookies = webkit_network_session_get_cookie_manager(session);
    g_autofree gchar *cookie_file = g_build_filename(data, "cookies.sqlite", NULL);

    webkit_cookie_manager_set_accept_policy(cookies, WEBKIT_COOKIE_POLICY_ACCEPT_ALWAYS);
    webkit_cookie_manager_set_persistent_storage(cookies, cookie_file, WEBKIT_COOKIE_PERSISTENT_STORAGE_SQLITE);
    return session;
}

static WebKitSettings *
create_settings(void)
{
    return webkit_settings_new_with_settings(
        "allow-file-access-from-file-urls", TRUE,
        "allow-universal-access-from-file-urls", TRUE,
        "enable-developer-extras", g_getenv("WALLVIEW_DEVELOPER_EXTRAS") != NULL,
        "enable-page-cache", FALSE,
        NULL);
}

int
main(int argc, char **argv)
{
    Browser browser = { 0 };
    g_autoptr(WebKitWebContext) context = NULL;
    g_autoptr(WebKitNetworkSession) session = NULL;
    g_autoptr(WebKitSettings) settings = NULL;
    WPEView *wpe_view;

    if (argc != 2) {
        g_printerr("usage: %s URI\n", argv[0]);
        return 2;
    }

    browser.uri = argv[1];
    browser.loop = g_main_loop_new(NULL, FALSE);
    context = webkit_web_context_new();
    session = create_network_session();
    settings = create_settings();

    browser.view = WEBKIT_WEB_VIEW(g_object_new(WEBKIT_TYPE_WEB_VIEW,
        "web-context", context,
        "network-session", session,
        "settings", settings,
        NULL));

    wpe_view = webkit_web_view_get_wpe_view(browser.view);
    if (!wpe_view) {
        g_printerr("WPE platform view not available\n");
        return 1;
    }
    wpe_toplevel_fullscreen(wpe_view_get_toplevel(wpe_view));

    g_signal_connect(browser.view, "web-process-terminated", G_CALLBACK(web_process_terminated), &browser);
    g_signal_connect(browser.view, "notify::is-web-process-responsive", G_CALLBACK(responsiveness_changed), &browser);
    g_signal_connect(browser.view, "load-changed", G_CALLBACK(load_changed), &browser);
    g_signal_connect(browser.view, "load-failed", G_CALLBACK(load_failed), &browser);
    g_signal_connect(browser.view, "load-failed-with-tls-errors", G_CALLBACK(load_failed_with_tls_errors), &browser);
    browser.agent_retry_seconds = 0;
    agent_connect(&browser);
    g_mkdir_with_parents(HEARTBEAT_DIRECTORY, 0755);
    heartbeat(NULL);
    g_timeout_add_seconds(HEARTBEAT_SECONDS, heartbeat, NULL);
    g_unix_signal_add(SIGTERM, quit, &browser);
    g_unix_signal_add(SIGINT, quit, &browser);

    webkit_web_view_load_uri(browser.view, browser.uri);
    g_main_loop_run(browser.loop);

    g_cancellable_cancel(browser.agent_cancellable);
    g_object_unref(browser.view);
    g_main_loop_unref(browser.loop);
    return 0;
}

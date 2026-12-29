#include <locale.h>
#include "socket.h"
#include <curl/curl.h>
#include <glib-unix.h>
#include <glib/gstdio.h>
#include <sys/socket.h>
extern const char *frost_language_header(void);
extern int page_socket(void *);
#include <gtk/gtk.h>
#include <string.h>
extern void *page_start(const char *, const unsigned char *, size_t, int, int, int, int, const gint64 *);
extern void page_resources(void *, void *);
extern const void *page_snapshot(const void *);
extern void snapshot_free(const void *);
extern void page_draw(void *, void *);
extern void page_free(void *);
extern void page_field(void *, unsigned, const char *);
extern char *page_navigation(const void *);
extern int page_action(void *, unsigned);
extern void render(void *, const unsigned char *, size_t);
typedef struct
{
    GtkWidget *box, *label, *view, *scene;
    struct Layer *layer;
    int image_count;
    guint resize_timer, watch, queued, tick;
    gboolean streaming, resize_pending;
    int last_width, last_height;
    char *url, *status;
    GString *log;
    GByteArray *source;
    GPtrArray *history, *resources;
    gint64 started;
    guint64 journal;
    gsize retained;
    int pos;
    GCancellable *cancel;
    GHashTable *tags;
    void *page;
    const void *snapshot;
    GList *fields, *videos;
    int vectors;
    unsigned action;
} Tab;
static GtkWidget *win, *book, *entry, *info, *sleep_btn;
static Tab *active;
static GtkWidget *toolbar;
extern const char *chrome_css(void);
static void load(Tab *);
static void go(Tab *, const char *);
static void tools_changed(void);
static void sync_bar(void)
{
    tools_changed();
    if (!active)
        return;
    gtk_entry_set_text(GTK_ENTRY(entry), active->url);
    gtk_label_set_text(GTK_LABEL(info), active->status ? active->status : "");
}
static void status(Tab *t, const char *s)
{
    if (active == t)
        tools_changed();
    g_free(t->status);
    t->status = g_strdup(s);
    if (t == active)
        gtk_label_set_text(GTK_LABEL(info), s);
}
static gboolean http(const char *s)
{
    return s && (g_ascii_strncasecmp(s, "https://", 8) == 0 || g_ascii_strncasecmp(s, "http://", 7) == 0);
}
static char *resolve(Tab *t, const char *s)
{
    if (http(s))
        return g_strdup(s);
    char *u = g_uri_resolve_relative(t->url, s, G_URI_FLAGS_PARSE_RELAXED, NULL);
    if (http(u))
        return u;
    g_free(u);
    return NULL;
}
static gboolean image_allowed(Tab *t, const char *url)
{
    if (!url)
        return FALSE;
    GUri *a = g_uri_parse(t->url, 0, NULL), *z = g_uri_parse(url, 0, NULL);
    gboolean allowed = a && z && g_uri_get_host(a) && g_uri_get_host(z) &&
                       !g_ascii_strcasecmp(g_uri_get_host(a), g_uri_get_host(z)) &&
                       g_uri_get_port(a) == g_uri_get_port(z) && !strcmp(g_uri_get_scheme(a), g_uri_get_scheme(z));
    if (a)
        g_uri_unref(a);
    if (z)
        g_uri_unref(z);
    return allowed;
}
static void reset_document(Tab *t)
{
    GtkTextBuffer *next = gtk_text_buffer_new(NULL);
    gtk_text_view_set_buffer(GTK_TEXT_VIEW(t->view), next);
    g_object_unref(next);
    g_hash_table_remove_all(t->tags);
}
static void request(Tab *, const char *, GtkTextMark *);
static int column_width = 900;
#include "blocks.h"
#include "network.h"
#include "panels.h"
static gboolean dark_view(GtkWidget *);
void emit(Tab *t, const char *text, const char *href, const char *color, int size, int flags)
{
    GtkTextBuffer *b = gtk_text_view_get_buffer(GTK_TEXT_VIEW(t->view));
    GtkTextIter end;
    gtk_text_buffer_get_end_iter(b, &end);
    if (flags & 8)
    {
        if (!images)
            return;
        char *u = resolve(t, text);
        if (u)
        {
            if (image_allowed(t, u))
            {
                GtkTextMark *mark = gtk_text_buffer_create_mark(b, NULL, &end, TRUE);
                g_object_set_data(G_OBJECT(mark), "layout", GINT_TO_POINTER(flags));
                request(t, u, mark);
                gtk_text_buffer_insert(b, &end, " ", 1);
            }
            g_free(u);
        }
        return;
    }
    char *key = g_strdup_printf("%d:%d:%zu:%s%s", flags, size, strlen(color), color, href);
    GtkTextTag *tag = g_hash_table_lookup(t->tags, key);
    if (!tag && g_hash_table_size(t->tags) < 4096)
    {
        tag = gtk_text_buffer_create_tag(b,
                                         NULL,
                                         "size",
                                         size * PANGO_SCALE,
                                         "weight",
                                         (flags & 1) ? 700 : 400,
                                         "style",
                                         (flags & 2) ? PANGO_STYLE_ITALIC : PANGO_STYLE_NORMAL,
                                         NULL);

        if (flags & 128)
            g_object_set(tag, "family", "monospace", NULL);
        GdkRGBA c;
        if (flags & 16)
            g_object_set(tag, "underline", PANGO_UNDERLINE_SINGLE, NULL);
        geometry(GTK_TEXT_VIEW(t->view), tag, flags);
        char **parts = g_strsplit(color, "|", 2);
        if (parts[0] && parts[1] && gdk_rgba_parse(&c, parts[1]))
            g_object_set(tag, "background-rgba", &c, NULL);
        if (parts[0] && gdk_rgba_parse(&c, parts[0]))
            g_object_set(tag, "foreground-rgba", &c, NULL);
        g_strfreev(parts);
        char *u = *href ? resolve(t, href) : NULL;
        if (u)
        {
            g_object_set(tag,
                         "foreground",
                         dark_view(t->view) ? "#95caff" : "#1264c5",
                         "underline",
                         PANGO_UNDERLINE_SINGLE,
                         NULL);
            g_object_set_data_full(G_OBJECT(tag), "url", u, g_free);
        }
        g_hash_table_insert(t->tags, key, tag);
    }
    else
        g_free(key);
    if (tag)
        gtk_text_buffer_insert_with_tags(b, &end, text, -1, tag, NULL);
    else
        gtk_text_buffer_insert(b, &end, text, -1);
}
// Feed only parsed colors and bounded numeric values to GTK's CSS parser.
void page_canvas(Tab *t, const char *bg, const char *fg)
{
    GdkRGBA b, f;
    if (!gdk_rgba_parse(&b, bg) || !gdk_rgba_parse(&f, fg))
        return;
    char *back = gdk_rgba_to_string(&b), *front = gdk_rgba_to_string(&f);
    char *css = g_strdup_printf("textview, textview text {background-color:%s;color:%s;}", back, front);
    GtkCssProvider *provider = g_object_get_data(G_OBJECT(t->view), "canvas");
    if (!provider)
    {
        provider = gtk_css_provider_new();
        gtk_style_context_add_provider(gtk_widget_get_style_context(t->view),
                                       GTK_STYLE_PROVIDER(provider),
                                       GTK_STYLE_PROVIDER_PRIORITY_APPLICATION);
        g_object_set_data_full(G_OBJECT(t->view), "canvas", provider, g_object_unref);
    }
    gtk_css_provider_load_from_data(provider, css, -1, NULL);
    g_free(back);
    g_free(front);
    g_free(css);
}
int card(Tab *t, const char *text, const char *bg, const char *fg, int radius, int pad, int flags)
{
    GdkRGBA b, f;
    if (!gdk_rgba_parse(&b, bg) || !gdk_rgba_parse(&f, fg))
        return 0;
    GtkTextView *v = GTK_TEXT_VIEW(t->view);
    GtkTextBuffer *buf = gtk_text_view_get_buffer(v);
    GtkTextIter end;
    gtk_text_buffer_get_end_iter(buf, &end);
    int off = gtk_text_iter_get_offset(&end);
    GtkTextChildAnchor *a = gtk_text_buffer_create_child_anchor(buf, &end);
    GtkWidget *w = gtk_label_new(text);
    gtk_label_set_line_wrap(GTK_LABEL(w), TRUE);
    gtk_label_set_line_wrap_mode(GTK_LABEL(w), PANGO_WRAP_WORD_CHAR);
    gtk_label_set_max_width_chars(GTK_LABEL(w), CLAMP((gtk_widget_get_allocated_width(t->view) - 140) / 11, 20, 68));
    gtk_label_set_selectable(GTK_LABEL(w), TRUE);
    char *back = gdk_rgba_to_string(&b), *front = gdk_rgba_to_string(&f);
    char *css =
        g_strdup_printf("label {background-color:%s;color:%s;border-radius:%dpx;padding:%dpx %dpx;font:15px Sans;}",
                        back,
                        front,
                        radius,
                        pad,
                        pad + 5);
    GtkCssProvider *provider = gtk_css_provider_new();
    gtk_css_provider_load_from_data(provider, css, -1, NULL);
    gtk_style_context_add_provider(gtk_widget_get_style_context(w),
                                   GTK_STYLE_PROVIDER(provider),
                                   GTK_STYLE_PROVIDER_PRIORITY_APPLICATION);
    g_object_unref(provider);
    g_free(back);
    g_free(front);
    g_free(css);
    gtk_widget_show(w);
    gint width, height;
    gtk_widget_get_preferred_width(w, NULL, &width);
    width = MIN(width, MAX(160, gtk_widget_get_allocated_width(t->view) - 140));
    gtk_widget_get_preferred_height_for_width(w, width, NULL, &height);
    gtk_widget_set_size_request(w, width, height);
    gtk_text_view_add_child_at_anchor(v, w, a);
    gtk_widget_show(w);
    if (flags & 96)
    {
        GtkTextIter start;
        gtk_text_buffer_get_iter_at_offset(buf, &start, off);
        gtk_text_buffer_get_end_iter(buf, &end);
        const char *name = flags & 32 ? "card-center" : "card-right";
        GtkTextTag *tag = gtk_text_tag_table_lookup(gtk_text_buffer_get_tag_table(buf), name);
        if (!tag)
            tag = gtk_text_buffer_create_tag(buf,
                                             name,
                                             "justification",
                                             flags & 32 ? GTK_JUSTIFY_CENTER : GTK_JUSTIFY_RIGHT,
                                             NULL);
        gtk_text_buffer_apply_tag(buf, tag, &start, &end);
    }
    return 1;
}

void page_title(Tab *t, const char *v)
{
    char *name = g_strdup(v);
    g_strdelimit(name, "\n\r\t", ' ');
    gtk_label_set_text(GTK_LABEL(t->label), g_strstrip(name));
    g_free(name);
}
void trace_line(Tab *t, const char *v)
{
    if(g_getenv("FROST_TRACE_JS") && g_str_has_prefix(v,"MSE "))g_printerr("%s\n",v);
    if (t->log->len > 65536)
    {
        char *cut = strchr(t->log->str + 16384, '\n');
        if (cut)
            g_string_erase(t->log, 0, cut - t->log->str + 1);
    }
    char *line = g_utf8_substring(v, 0, MIN(4096, g_utf8_strlen(v, -1)));
    g_string_append_printf(t->log, "%s\n", line);
    g_free(line);
    if (active == t)
        tools_changed();
}
typedef struct
{
    Tab *t;
    char *url;
    GtkTextMark *mark;
    GWeakRef area;
    gpointer picture;
    gboolean anonymous_image;
    void *page;
    unsigned action;
    GByteArray *data;
    GCancellable *cancel;
    int dark, viewport, height, motion;
    gint64 start, end;
    long version, code;
    char error[CURL_ERROR_SIZE];
} Job;
static void release_job(Job *j)
{
    g_free(j->url);
    g_weak_ref_clear(&j->area);
    g_clear_object(&j->mark);
    g_byte_array_unref(j->data);
    page_free(j->page);
    g_free(j);
}
static size_t receive(char *p, size_t a, size_t b, void *ctx)
{
    Job *j = ctx;
    if (g_cancellable_is_cancelled(j->cancel) || j->data->len + a * b > 2 * 1024 * 1024)
        return 0;
    g_byte_array_append(j->data, (guint8 *)p, a * b);
    return a * b;
}
extern void *profile_read(const char *, CURL *);
extern void profile_write(const char *, void *, const char *);
void import_cookie(CURL *h, const char *line)
{
    curl_easy_setopt(h, CURLOPT_COOKIELIST, line);
}
static void fetch(GTask *task, gpointer src, gpointer data, GCancellable *c)
{
    Job *j = data;
    if (j->page)
    {
        g_task_return_boolean(task, page_action(j->page, j->action));
        return;
    }
    CURL *h = curl_easy_init();
    if (!h)
    {
        g_task_return_boolean(task, FALSE);
        return;
    }
    curl_easy_setopt(h, CURLOPT_URL, j->url);
    curl_easy_setopt(h, CURLOPT_PROTOCOLS_STR, "http,https");
    curl_easy_setopt(h, CURLOPT_FOLLOWLOCATION, (j->picture || j->mark) ? 0L : 1L);
    curl_easy_setopt(h, CURLOPT_MAXREDIRS, 6L);
    curl_easy_setopt(h, CURLOPT_TIMEOUT, 18L);
    curl_easy_setopt(h, CURLOPT_USERAGENT, "Frost/0.1");
    curl_easy_setopt(h, CURLOPT_ACCEPT_ENCODING, "");
    curl_easy_setopt(h, CURLOPT_WRITEFUNCTION, receive);
    curl_easy_setopt(h, CURLOPT_WRITEDATA, j);
    curl_easy_setopt(h, CURLOPT_ERRORBUFFER, j->error);
    curl_easy_setopt(h, CURLOPT_FAILONERROR, 1L);
    struct curl_slist *route = NULL;
    if (j->anonymous_image && frost_public_script(h, &route) != CURLE_OK) {
        curl_easy_cleanup(h);
        curl_slist_free_all(route);
        g_task_return_boolean(task, FALSE);
        return;
    }
    struct curl_slist *headers = curl_slist_append(NULL, frost_language_header());
    curl_easy_setopt(h, CURLOPT_HTTPHEADER, headers);
    curl_easy_setopt(h, CURLOPT_COOKIEFILE, "");
    void *jar = j->anonymous_image ? NULL : profile_read(j->url, h);
    gint64 epoch = g_get_real_time();
    j->start = g_get_monotonic_time();
    CURLcode result = curl_easy_perform(h);
    if (j->anonymous_image) {
        struct curl_header *allow = NULL;
        char *mime = NULL;
        curl_easy_getinfo(h, CURLINFO_CONTENT_TYPE, &mime);
        if (!mime || g_ascii_strncasecmp(mime, "image/", 6) ||
            curl_easy_header(h, "Access-Control-Allow-Origin", 0, CURLH_HEADER, -1, &allow) != CURLHE_OK ||
            allow->amount != 1 || strcmp(allow->value, "*")) {
            g_byte_array_set_size(j->data, 0);
            result = CURLE_REMOTE_ACCESS_DENIED;
        }
    }
    j->end = g_get_monotonic_time();
    curl_off_t first_byte = 0;
    curl_easy_getinfo(h, CURLINFO_STARTTRANSFER_TIME_T, &first_byte);
    gint64 timing[] = {epoch / 1000, (epoch + first_byte) / 1000, (epoch + j->end - j->start) / 1000};
    j->version = frost_http_version(h);
    curl_easy_getinfo(h, CURLINFO_RESPONSE_CODE, &j->code);
    struct curl_slist *cookies = NULL;
    curl_easy_getinfo(h, CURLINFO_COOKIELIST, &cookies);
    GString *lines = g_string_new(NULL);
    for (struct curl_slist *i = cookies; i; i = i->next)
        g_string_append_printf(lines, "%s\n", i->data);
    profile_write(j->url, jar, lines->str);
    g_string_free(lines, TRUE);
    curl_slist_free_all(cookies);
    char *url = NULL;
    curl_easy_getinfo(h, CURLINFO_EFFECTIVE_URL, &url);
    if (url)
    {
        char *copy = g_strdup(url);
        g_free(j->url);
        j->url = copy;
    }
    curl_easy_cleanup(h);
    curl_slist_free_all(route);
    curl_slist_free_all(headers);
    if (!j->picture && !j->mark && result == CURLE_OK && !g_cancellable_is_cancelled(c))
        j->page = page_start(j->url, j->data->data, j->data->len, j->dark, j->viewport, j->height, j->motion, timing);
    g_task_return_boolean(task, result == CURLE_OK);
}
static void resize_image(GdkPixbufLoader *loader, int width, int height, gpointer user)
{
    if (width < 1 || height < 1)
        return;
    double scale = MIN(640.0 / width, 360.0 / height);
    if (scale < 1)
        gdk_pixbuf_loader_set_size(loader, MAX(1, (int)(width * scale)), MAX(1, (int)(height * scale)));
}
static void activate_control(GtkWidget *, Tab *);
static void item(GtkWidget *, const char *, int, const char *);
static gboolean context_menu(GtkWidget *, GdkEventButton *, Tab *);
static void add_tab(void);
static void run_action(Tab *, unsigned);
extern void page_present(void *,Tab *);
#include "media.h"
#include "mse.h"
static void queue_request(Tab *, const char *, GtkTextMark *, GtkWidget *, gpointer);
extern int public_image_allowed(const char *, const char *);
#include "scene.h"
static void run_action(Tab *, unsigned);
static gboolean wake_page(gint fd, GIOCondition cond, gpointer data)
{
    Tab *t = data;
    t->watch = 0;
    char byte[128];
    if ((cond & G_IO_IN) && recv(fd, byte, sizeof byte, MSG_DONTWAIT) > 0)
        run_action(t, 0);
    return G_SOURCE_REMOVE;
}
extern unsigned page_delay(void *);
extern int page_idle(void *);
static gboolean tick_page(gpointer data)
{
    Tab *t = data;
    t->tick = 0;
    run_action(t, 0);
    return G_SOURCE_REMOVE;
}
static void watch_page(Tab *t)
{
    guint ms = page_delay(t->page);
    if (ms)
        t->tick = g_timeout_add(MAX(ms, t == active ? 16u : 1000u), tick_page, t);
    t->watch = g_unix_fd_add(page_socket(t->page), G_IO_IN | G_IO_HUP | G_IO_ERR, wake_page, t);
}

static void ready(GObject *o, GAsyncResult *r, gpointer ctx)
{
    Job *j = g_task_get_task_data(G_TASK(r));
    if (g_cancellable_is_cancelled(j->cancel))
        return;
    Tab *t = j->t;
    gboolean ok = g_task_propagate_boolean(G_TASK(r), NULL);
    if (j->end)
        net_record(t, j->url, "GET", j->code, j->version, j->start, j->end, j->data->data, j->data->len, j->data->len);
    if (j->page)
        page_resources(j->page, t);
    GtkTextBuffer *b = gtk_text_view_get_buffer(GTK_TEXT_VIEW(t->view));
    if (j->mark || j->picture)
    {
        g_autoptr(GtkWidget) area = g_weak_ref_get(&j->area);
        if (j->picture && !area)
            return;
        if (j->mark && gtk_text_mark_get_buffer(j->mark) != b)
            return;
        if (ok)
        {
            GdkPixbufLoader *loader = gdk_pixbuf_loader_new();
            g_signal_connect(loader, "size-prepared", G_CALLBACK(resize_image), NULL);
            gboolean valid = gdk_pixbuf_loader_write(loader, j->data->data, j->data->len, NULL);
            valid = gdk_pixbuf_loader_close(loader, NULL) && valid;
            GdkPixbuf *p = valid ? gdk_pixbuf_loader_get_pixbuf(loader) : NULL;
            Element *element = j->picture;
            if (p && element)
            {
                element->image = g_object_ref(p);
                gtk_widget_queue_draw(area);
            }
            else if (p)
            {
                GtkTextIter it;
                gtk_text_buffer_get_iter_at_mark(b, &it, j->mark);
                gtk_text_buffer_insert_pixbuf(b, &it, p);
                anchor_style(GTK_TEXT_VIEW(t->view),
                             &it,
                             GPOINTER_TO_INT(g_object_get_data(G_OBJECT(j->mark), "layout")));
            }
            g_object_unref(loader);
        }
        if (j->mark)
            gtk_text_buffer_delete_mark(b, j->mark);
        return;
    }
    if (j->action && ok && j->page) {
        g_autofree char *target = page_navigation(j->page);
        if (target) {
            go(t, target);
            return;
        }
    }
    gboolean live = t->streaming;
    if (live && ok && page_idle(j->page))
    {
        page_present(j->page,t);
        t->streaming = FALSE;
        t->page = j->page;
        j->page = NULL;
        if (t->resize_pending)
            resize_scene(t);
        watch_page(t);
        if (t->queued)
        {
            unsigned id = t->queued;
            t->queued = 0;
            run_action(t, id);
        }
        return;
    }
    GHashTable *values = NULL;
    gpointer focus = NULL;
    int pos = 0, anchor = 0;
    if (live)
    {
        t->streaming = FALSE;
        values = g_hash_table_new_full(g_direct_hash, g_direct_equal, NULL, g_free);
        for (GList *i = t->fields; i; i = i->next)
        {
            gpointer key = g_object_get_data(i->data, "id");
            if (gtk_widget_is_focus(i->data))
            {
                focus = key;
                pos = gtk_editable_get_position(i->data);
                g_object_get(i->data, "selection-bound", &anchor, NULL);
            }
            g_hash_table_insert(values, key, g_strdup(gtk_entry_get_text(i->data)));
        }
        g_cancellable_cancel(t->cancel);
        g_clear_object(&t->cancel);
        t->cancel = g_cancellable_new();
    }
    g_list_free(t->fields);
    t->fields = NULL;
    if (t->scene)
    {
        video_detach(t);
        gtk_widget_destroy(t->scene);
        t->scene = NULL;
        GtkWidget *scroll = gtk_widget_get_parent(t->view);
        gtk_widget_set_no_show_all(scroll, FALSE);
        gtk_widget_show(scroll);
    }
    ((DocumentView *)t->view)->count = 0;
    ((DocumentView *)t->view)->center = FALSE;
    gtk_text_view_set_top_margin(GTK_TEXT_VIEW(t->view), 40);
    reset_document(t);
    gtk_widget_queue_resize(t->view);
    b = gtk_text_view_get_buffer(GTK_TEXT_VIEW(t->view));
    gtk_widget_set_sensitive(t->view, TRUE);
    if (j->action || live)
    {
        if (!ok)
        {
            if (values)
                g_hash_table_unref(values);
            status(t, "Процесс страницы остановлен · F5 — перезагрузка");
            return;
        }
        t->page = j->page;
        j->page = NULL;
        snapshot_free(t->snapshot);
        t->snapshot = page_snapshot(t->page);
        page_draw(t->page, t);
        page_present(t->page,t);
        if (t == active)
            tools_changed();
        video_prune(t);
        watch_page(t);
        if (live)
        {
            for (GList *i = t->fields; i; i = i->next)
            {
                gpointer key = g_object_get_data(i->data, "id");
                const char *text = g_hash_table_lookup(values, key);
                if (text)
                    gtk_entry_set_text(i->data, text);
                if (focus == key && active == t)
                {
                    gtk_widget_grab_focus(i->data);
                    gtk_editable_select_region(i->data, anchor, pos);
                }
            }
            g_hash_table_unref(values);
            if (t->queued)
            {
                unsigned id = t->queued;
                t->queued = 0;
                run_action(t, id);
            }
            return;
        }
        status(t, "Frost   /   DOM обновлён   /   F12 — инструменты");
        return;
    }
    if (!ok)
    {
        trace_line(t, j->error);
        status(t, "Ошибка загрузки · лимит Glacier 2 МиБ");
        gtk_text_buffer_set_text(b, j->error, -1);
        return;
    }
    g_free(t->url);
    t->url = g_strdup(j->url);
    t->source = g_byte_array_ref(j->data);
    if (active == t)
        sync_bar();
    if (j->page)
    {
        t->page = j->page;
        j->page = NULL;
        snapshot_free(t->snapshot);
        t->snapshot = page_snapshot(t->page);
        page_draw(t->page, t);
        page_present(t->page,t);
        if (t == active)
            tools_changed();
        video_prune(t);
        watch_page(t);
    }
    else if (j->data->len)
    {
        trace_line(t, "Сбой процесса страницы · упрощённый режим");
        render(t, j->data->data, j->data->len);
    }
    char *s = g_strdup_printf("Frost   /   %u КиБ HTML   /   F12 — инструменты", j->data->len / 1024);
    status(t, s);
    g_free(s);
}
static gboolean dark_view(GtkWidget *w)
{
    GdkRGBA fg;
    gtk_style_context_get_color(gtk_widget_get_style_context(w), GTK_STATE_FLAG_NORMAL, &fg);
    return fg.red * .3 + fg.green * .6 + fg.blue * .1 > .55;
}
static void request(Tab *t, const char *u, GtkTextMark *m)
{
    queue_request(t, u, m, NULL, NULL);
}
static void queue_request(Tab *t, const char *u, GtkTextMark *m, GtkWidget *area, gpointer picture)
{
    Job *j = g_new0(Job, 1);
    g_weak_ref_init(&j->area, area);
    j->picture = picture;
    j->anonymous_image = picture && !image_allowed(t, u);
    j->t = t;
    j->motion = motion;
    j->dark = dark_view(t->view);
    j->height = viewport(t, 1);
    j->viewport = gtk_widget_get_allocated_width(win);
    if (j->viewport < 100)
        j->viewport = 1060;
    j->url = g_strdup(u);
    j->mark = m ? g_object_ref(m) : NULL;
    if (!picture && !m && t->page)
    {
        j->page = t->page;
        t->page = NULL;
        j->action = t->action;
    }
    j->data = g_byte_array_new();
    j->cancel = t->cancel;
    GTask *task = g_task_new(NULL, t->cancel, ready, NULL);
    g_task_set_task_data(task, j, (GDestroyNotify)release_job);
    g_task_run_in_thread(task, fetch);
    g_object_unref(task);
}
static void activate_control(GtkWidget *w, Tab *t)
{
    unsigned id = GPOINTER_TO_UINT(g_object_get_data(G_OBJECT(w), "id"));
    if (t->streaming)
        t->queued = id;
    else if (t->page)
        run_action(t, id);
}
// Reserve three action IDs above all DOM control IDs. Keep queued
// keyboard commands associated with the tab that received the gesture.
enum { MEDIA_FORWARD = G_MAXUINT - 2, MEDIA_BACK, MEDIA_TOGGLE };
static void run_action(Tab *t, unsigned id)
{
    if (id >= MEDIA_FORWARD)
    {
        if (!t->page) return;
        page_toggle(t->page, id == MEDIA_TOGGLE ? 0 : id == MEDIA_BACK ? 5 : 6);
        id = 0;
    }
    if (t->tick)
    {
        g_source_remove(t->tick);
        t->tick = 0;
    }
    if (t->watch)
    {
        g_source_remove(t->watch);
        t->watch = 0;
    }
    t->action = id;
    if (!id)
    {
        t->streaming = TRUE;
        request(t, t->url, NULL);
        return;
    }
    for (GList *l = t->fields; l; l = l->next)
    {
        GtkWidget *f = l->data;
        if (GPOINTER_TO_UINT(g_object_get_data(G_OBJECT(f), "id")) == G_MAXUINT)
            continue;
        page_field(t->page, GPOINTER_TO_UINT(g_object_get_data(G_OBJECT(f), "id")), gtk_entry_get_text(GTK_ENTRY(f)));
    }

    gtk_widget_set_sensitive(t->scene ? t->scene : t->view, FALSE);
    g_cancellable_cancel(t->cancel);
    g_clear_object(&t->cancel);
    t->cancel = g_cancellable_new();
    status(t, "Выполняется обработчик…");
    request(t, t->url, NULL);
}
void control(Tab *t, unsigned id, int kind, const char *value, const char *hint, int flags)
{
    GtkTextView *v = GTK_TEXT_VIEW(t->view);
    GtkTextBuffer *b = gtk_text_view_get_buffer(v);
    GtkTextIter end;
    gtk_text_buffer_get_end_iter(b, &end);
    GtkTextChildAnchor *a = gtk_text_buffer_create_child_anchor(b, &end);
    anchor_style(v, &end, flags);
    GtkWidget *w = kind == 3 ? gtk_button_new_with_label(value) : gtk_entry_new();
    g_object_set_data(G_OBJECT(w), "id", GUINT_TO_POINTER(id));
    g_signal_connect(w, kind == 3 ? "clicked" : "activate", G_CALLBACK(activate_control), t);
    if (kind != 3)
    {
        gtk_widget_set_name(w, "web-field");
        gtk_entry_set_visibility(GTK_ENTRY(w), kind != 2);
        gtk_entry_set_placeholder_text(GTK_ENTRY(w), hint);
        gtk_entry_set_width_chars(GTK_ENTRY(w), 32);
        gtk_entry_set_text(GTK_ENTRY(w), value);
        t->fields = g_list_append(t->fields, w);
    }
    gtk_text_view_add_child_at_anchor(v, w, a);
    gtk_widget_show(w);
}
static void add_tab(void);
static void action(GtkWidget *, gpointer);
static void menu_link(GtkMenuItem *item, gpointer arg)
{
    const char *url = g_object_get_data(G_OBJECT(item), "url");
    if (GPOINTER_TO_INT(arg) == 1)
        gtk_clipboard_set_text(gtk_clipboard_get(GDK_SELECTION_CLIPBOARD), url, -1);
    else
    {
        add_tab();
        go(active, url);
    }
}
static void item(GtkWidget *menu, const char *name, int code, const char *url)
{
    GtkWidget *b = gtk_menu_item_new_with_label(name);
    if (url)
        g_object_set_data_full(G_OBJECT(b), "url", g_strdup(url), g_free);
    g_signal_connect(b, "activate", url ? G_CALLBACK(menu_link) : G_CALLBACK(action), GINT_TO_POINTER(code));
    gtk_menu_shell_append(GTK_MENU_SHELL(menu), b);
}
static gboolean context_menu(GtkWidget *w, GdkEventButton *e, Tab *t)
{
    if (e->button != 3)
        return FALSE;
    GtkWidget *menu = gtk_menu_new();
    GtkTextView *v = GTK_TEXT_VIEW(w);
    GtkTextIter it;
    int x, y;
    gtk_text_view_window_to_buffer_coords(v, GTK_TEXT_WINDOW_WIDGET, e->x, e->y, &x, &y);
    if (gtk_text_view_get_iter_at_location(v, &it, x, y))
    {
        GSList *tags = gtk_text_iter_get_tags(&it);
        for (GSList *i = tags; i; i = i->next)
        {
            const char *url = g_object_get_data(i->data, "url");
            if (url)
            {
                item(menu, "Открыть в новой вкладке", 0, url);
                item(menu, "Копировать адрес ссылки", 1, url);
                break;
            }
        }
        g_slist_free(tags);
    }
    if (gtk_text_buffer_get_has_selection(gtk_text_view_get_buffer(v)))
        item(menu, "Копировать", 10, NULL);
    item(menu, "Назад", 1, NULL);
    item(menu, "Обновить", 3, NULL);
    item(menu, "Новая вкладка", 5, NULL);
    item(menu, "Настройки…", 9, NULL);
    item(menu, "Инструменты    F12", 7, NULL);
    g_signal_connect_swapped(menu, "selection-done", G_CALLBACK(gtk_widget_destroy), menu);
    gtk_widget_show_all(menu);
    gtk_menu_popup_at_pointer(GTK_MENU(menu), (GdkEvent *)e);
    return TRUE;
}

static gboolean click(GtkWidget *w, GdkEventButton *e, Tab *t)
{
    GtkTextView *v = GTK_TEXT_VIEW(w);
    GtkTextIter it;
    int x, y;
    if (e->button != 1 || gtk_text_buffer_get_has_selection(gtk_text_view_get_buffer(v)))
        return FALSE;
    gtk_text_view_window_to_buffer_coords(v, GTK_TEXT_WINDOW_WIDGET, e->x, e->y, &x, &y);
    if (!gtk_text_view_get_iter_at_location(v, &it, x, y))
        return FALSE;
    GSList *tags = gtk_text_iter_get_tags(&it);
    char *u = tags ? g_strdup(g_object_get_data(tags->data, "url")) : NULL;
    g_slist_free(tags);
    if (u)
    {
        go(t, u);
        g_free(u);
        return TRUE;
    }
    return FALSE;
}
static void discard(Tab *t)
{
    net_reset(t);
    if (t->resize_timer)
    {
        g_source_remove(t->resize_timer);
        t->resize_timer = 0;
    }
    if (t->tick)
    {
        g_source_remove(t->tick);
        t->tick = 0;
    }
    if (t->watch)
        g_source_remove(t->watch);
    t->watch = t->queued = t->streaming = t->resize_pending = 0;
    g_clear_pointer(&t->source, g_byte_array_unref);
    snapshot_free(t->snapshot);
    t->snapshot = NULL;
    page_free(t->page);
    t->page = NULL;
    g_list_free(t->fields);
    t->fields = NULL;
    if (t->cancel)
    {
        g_cancellable_cancel(t->cancel);
        g_clear_object(&t->cancel);
    }
    g_list_free_full(t->videos, g_object_unref);
    t->videos = NULL;
    if (t->view)
        g_signal_handlers_disconnect_by_data(t->view, t);
    t->view = NULL;
    t->scene = NULL;
    GList *l = gtk_container_get_children(GTK_CONTAINER(t->box));
    for (GList *i = l; i; i = i->next)
        gtk_widget_destroy(i->data);
    g_list_free(l);
    g_hash_table_remove_all(t->tags);
}
static void load(Tab *t)
{
    discard(t);
    g_string_truncate(t->log, 0);
    gtk_label_set_text(GTK_LABEL(t->label), *t->url ? t->url : "Новая вкладка");
    status(t, "Загрузка…");
    {
        GtkWidget *scroll = gtk_scrolled_window_new(NULL, NULL);
        gtk_box_pack_start(GTK_BOX(t->box), scroll, TRUE, TRUE, 0);
        t->view = g_object_new(document_view_get_type(), NULL);
        g_signal_connect(t->view, "size-allocate", G_CALLBACK(position_page), NULL);
        g_object_set(t->view,
                     "editable",
                     FALSE,
                     "cursor-visible",
                     FALSE,
                     "wrap-mode",
                     GTK_WRAP_WORD_CHAR,
                     "left-margin",
                     44,
                     "right-margin",
                     44,
                     "top-margin",
                     40,
                     "pixels-below-lines",
                     6,
                     NULL);
        g_signal_connect(t->view, "button-press-event", G_CALLBACK(context_menu), t);
        g_signal_connect(t->view, "size-allocate", G_CALLBACK(margins), NULL);
        g_signal_connect(t->view, "button-release-event", G_CALLBACK(click), t);
        gtk_container_add(GTK_CONTAINER(scroll), t->view);
        if (*t->url)
        {
            t->cancel = g_cancellable_new();
            request(t, t->url, NULL);
        }
        else
        {
            status(t, "fimOS    /    Ctrl+L — адрес    ·    Ctrl+T — вкладка    ·    Ctrl+W — закрыть");
            gtk_text_view_set_justification(GTK_TEXT_VIEW(t->view), GTK_JUSTIFY_CENTER);
            gtk_text_view_set_top_margin(GTK_TEXT_VIEW(t->view), 110);
            emit(t, "Frost\n", "", "#458dd1", 40, 1);
            emit(t, "Начальная страница\n\n", "", "", 18, 0);
            emit(t, "Википедия", "https://ru.wikipedia.org/", "", 16, 1);
            emit(t, "     ·     ", "", "", 16, 0);
            emit(t, "Rust", "https://www.rust-lang.org/", "", 16, 1);
        }
    }
    gtk_widget_show_all(t->box);
    if (active == t)
        sync_bar();
}
static void go(Tab *t, const char *u)
{
    if (*u && !http(u))
    {
        status(t, "Поддерживаются только HTTP и HTTPS");
        return;
    }
    char *copy = g_strdup(u);
    g_ptr_array_set_size(t->history, t->pos + 1);
    g_ptr_array_add(t->history, g_strdup(copy));
    t->pos++;
    g_free(t->url);
    t->url = copy;
    load(t);
}
static void enter(GtkEntry *e)
{
    char *q = g_strdup(gtk_entry_get_text(e));
    g_strstrip(q);
    if (!*q || http(q))
        go(active, q);
    else if (strstr(q, "://"))
        status(active, "Нужен HTTP или HTTPS");
    else if (!strchr(q, ' ') && (strchr(q, '.') || g_str_has_prefix(q, "localhost")))
    {
        char *u = g_strconcat("https://", q, NULL);
        go(active, u);
        g_free(u);
    }
    else
    {
        char *s = g_uri_escape_string(q, NULL, FALSE),
             *u = g_strconcat("https://lite.duckduckgo.com/lite/?q=", s, NULL);
        go(active, u);
        g_free(s);
        g_free(u);
    }
    g_free(q);
}
static void switched(GtkNotebook *n, GtkWidget *w, guint i, gpointer data)
{
    Tab *t = g_object_get_data(G_OBJECT(w), "tab");
    if (active && active != t && gtk_toggle_button_get_active(GTK_TOGGLE_BUTTON(sleep_btn)))
        discard(active);
    GtkWidget *old = gtk_widget_get_parent(toolbar);
    if (old != w)
    {
        if (old)
            gtk_container_remove(GTK_CONTAINER(old), toolbar);
        gtk_box_pack_start(GTK_BOX(w), toolbar, FALSE, FALSE, 0);
        gtk_box_reorder_child(GTK_BOX(w), toolbar, 0);
    }
    active = t;
    if (!t->view)
        load(t);
    sync_bar();
}
static GtkWidget *plus;
static gboolean plus_draw(GtkWidget *w, cairo_t *cr, gpointer data)
{
    double h = gtk_widget_get_allocated_height(w), y = (h - 17) / 2.;
    gboolean hover = gtk_widget_get_state_flags(w) & GTK_STATE_FLAG_PRELIGHT;
    cairo_move_to(cr, 2, y + .5);
    cairo_line_to(cr, 26, y + .5);
    cairo_line_to(cr, 33, y + 16.5);
    cairo_line_to(cr, 9, y + 16.5);
    cairo_close_path(cr);
    cairo_pattern_t *fill = cairo_pattern_create_linear(0, y, 0, y + 17);
    cairo_pattern_add_color_stop_rgb(fill, 0, hover ? 1 : .77, hover ? 1 : .87, 1);
    cairo_pattern_add_color_stop_rgb(fill, 1, hover ? .73 : .45, hover ? .86 : .64, .9);
    cairo_set_source(cr, fill);
    cairo_fill_preserve(cr);
    cairo_pattern_destroy(fill);
    cairo_set_line_width(cr, 1);
    cairo_set_source_rgb(cr, .21, .38, .65);
    cairo_stroke(cr);
    cairo_set_source_rgb(cr, .1, .24, .45);
    cairo_set_line_width(cr, 1.6);
    cairo_move_to(cr, 14, y + 8.5);
    cairo_line_to(cr, 22, y + 8.5);
    cairo_move_to(cr, 18, y + 4.5);
    cairo_line_to(cr, 18, y + 12.5);
    cairo_stroke(cr);
    return TRUE;
}
static void place_plus(void)
{
    GtkNotebook *n = GTK_NOTEBOOK(book);
    GtkWidget *last = gtk_notebook_get_nth_page(n, -1);
    if (!last)
        return;
    GtkWidget *row = gtk_notebook_get_tab_label(n, last), *old = gtk_widget_get_parent(plus);
    if (old == row)
        return;
    if (old)
        gtk_container_remove(GTK_CONTAINER(old), plus);
    gtk_box_pack_end(GTK_BOX(row), plus, FALSE, FALSE, 0);
    gtk_widget_show(plus);
}
static void reorder_tabs(GtkNotebook *n, GtkWidget *page, guint i, gpointer data)
{
    place_plus();
}
static void close_tab(GtkWidget *button, GtkWidget *page)
{
    int i = gtk_notebook_page_num(GTK_NOTEBOOK(book), page);
    if (i < 0)
        return;
    gtk_notebook_set_current_page(GTK_NOTEBOOK(book), i);
    action(NULL, GINT_TO_POINTER(6));
}
static void add_tab(void)
{
    Tab *t = g_new0(Tab, 1);
    t->log = g_string_new(NULL);
    t->pos = -1;
    t->history = g_ptr_array_new_with_free_func(g_free);
    t->tags = g_hash_table_new_full(g_str_hash, g_str_equal, g_free, NULL);
    t->box = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0);
    g_signal_connect(t->box, "size-allocate", G_CALLBACK(size_changed), t);
    t->label = gtk_label_new("");
    gtk_label_set_ellipsize(GTK_LABEL(t->label), PANGO_ELLIPSIZE_END);
    gtk_label_set_width_chars(GTK_LABEL(t->label), 20);
    gtk_label_set_single_line_mode(GTK_LABEL(t->label), TRUE);
    g_object_set_data(G_OBJECT(t->box), "tab", t);
    GtkWidget *page = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0);
    gtk_box_pack_end(GTK_BOX(page), t->box, TRUE, TRUE, 0);
    g_object_set_data(G_OBJECT(page), "tab", t);
    gtk_widget_show_all(page);
    go(t, "");
    GtkWidget *row = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 1);
    GtkWidget *cap = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 3);
    gtk_widget_set_name(cap, "cap");
    gtk_box_pack_start(GTK_BOX(row), cap, FALSE, FALSE, 0);
    gtk_container_add(GTK_CONTAINER(cap), t->label);
    GtkWidget *close = gtk_button_new_with_label("×");
    gtk_widget_set_name(close, "tab-close");
    gtk_widget_set_tooltip_text(close, "Закрыть вкладку");
    g_signal_connect(close, "clicked", G_CALLBACK(close_tab), page);
    gtk_container_add(GTK_CONTAINER(cap), close);
    gtk_widget_show_all(row);
    int i = gtk_notebook_append_page(GTK_NOTEBOOK(book), page, row);
    place_plus();
    gtk_notebook_set_tab_reorderable(GTK_NOTEBOOK(book), page, TRUE);
    gtk_notebook_set_current_page(GTK_NOTEBOOK(book), i);
    gtk_widget_grab_focus(entry);
}
static void action(GtkWidget *w, gpointer data)
{
    int k = GPOINTER_TO_INT(data);
    Tab *t = active;
    if (k == 1 || k == 2)
    {
        {
            int p = t->pos + (k == 1 ? -1 : 1);
            if (p >= 0 && p < (int)t->history->len)
            {
                t->pos = p;
                g_free(t->url);
                char *item = g_ptr_array_index(t->history, p);
                t->url = g_strdup(item);
                load(t);
            }
        }
    }
    else if (k == 3)
    {
            load(t);
    }
    else if (k == 5)
        add_tab();
    else if (k == 6)
    {
        if (gtk_notebook_get_n_pages(GTK_NOTEBOOK(book)) == 1)
        {
            gtk_window_close(GTK_WINDOW(win));
            return;
        }
        gtk_container_remove(GTK_CONTAINER(gtk_widget_get_parent(toolbar)), toolbar);
        discard(t);
        active = NULL;
        if (gtk_widget_get_parent(plus))
            gtk_container_remove(GTK_CONTAINER(gtk_widget_get_parent(plus)), plus);
        gtk_notebook_remove_page(GTK_NOTEBOOK(book), gtk_notebook_get_current_page(GTK_NOTEBOOK(book)));
        place_plus();
        g_ptr_array_unref(t->history);
        g_hash_table_unref(t->tags);
        g_free(t->url);
        g_free(t->status);
        g_string_free(t->log, TRUE);
        g_free(t);
    }
    else if (k == 7)
    {
            advanced(t);
    }
    else if (k == 8)
        go(t, home ? home : "");
    else if (k == 9)
        settings();
    else if (k == 10 && GTK_IS_TEXT_VIEW(t->view))
        gtk_text_buffer_copy_clipboard(gtk_text_view_get_buffer(GTK_TEXT_VIEW(t->view)),
                                       gtk_clipboard_get(GDK_SELECTION_CLIPBOARD));
}
static gboolean key(GtkWidget *w, GdkEventKey *e, gpointer data)
{
    int k = 0;
    if (e->keyval == GDK_KEY_F11)
    {
        if (gdk_window_get_state(gtk_widget_get_window(win)) & GDK_WINDOW_STATE_FULLSCREEN)
            gtk_window_unfullscreen(GTK_WINDOW(win));
        else
            gtk_window_fullscreen(GTK_WINDOW(win));
        return TRUE;
    }
    if (e->keyval == GDK_KEY_F12)
        k = 7;
    if (e->keyval == GDK_KEY_F5)
        k = 3;
    if (e->state & GDK_CONTROL_MASK)
        switch (e->keyval)
        {
        case GDK_KEY_Left:
        case GDK_KEY_Right:
        case GDK_KEY_space:
            if (active && (active->page || active->streaming))
            {
                GtkWidget *focus = gtk_window_get_focus(GTK_WINDOW(win));
                if (e->keyval != GDK_KEY_space && (GTK_IS_EDITABLE(focus) || GTK_IS_TEXT_VIEW(focus)))
                    break;
                unsigned action = e->keyval == GDK_KEY_space ? MEDIA_TOGGLE :
                                  e->keyval == GDK_KEY_Left ? MEDIA_BACK : MEDIA_FORWARD;
                if (active->streaming)
                    active->queued = action;
                else
                    run_action(active, action);
                return TRUE;
            }
            break;
        case GDK_KEY_comma:
            k = 9;
            break;
        case GDK_KEY_l:
            gtk_widget_grab_focus(entry);
            gtk_editable_select_region(GTK_EDITABLE(entry), 0, -1);
            return TRUE;
        case GDK_KEY_t:
            k = 5;
            break;
        case GDK_KEY_w:
            k = 6;
            break;
        case GDK_KEY_r:
            k = 3;
            break;
        }
    if (k)
        action(NULL, GINT_TO_POINTER(k));
    return k != 0;
}
void browser(const char *url)
{
    char *dir = g_build_filename(g_get_user_data_dir(), "frost", "cookies", NULL);
    g_setenv("FROST_PROFILE", dir, FALSE);
    g_free(dir);
    char *session = g_dir_make_tmp("frost-session-XXXXXX", NULL);
    if (session)
        g_setenv("FROST_SESSION", session, TRUE);
    gtk_init(NULL, NULL);
    setlocale(LC_NUMERIC, "C");
    curl_global_init(CURL_GLOBAL_DEFAULT);
    win = gtk_window_new(GTK_WINDOW_TOPLEVEL);
    gtk_window_set_title(GTK_WINDOW(win), "Frost · fimOS");
    gtk_window_set_default_size(GTK_WINDOW(win), 1060, 700);
    g_signal_connect(win, "destroy", G_CALLBACK(gtk_main_quit), NULL);
    g_signal_connect(win, "key-press-event", G_CALLBACK(key), NULL);
    GtkWidget *root = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0), *bar = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 5);
    gtk_container_add(GTK_CONTAINER(win), root);
    toolbar = g_object_ref_sink(bar);
    gtk_widget_set_name(bar, "toolbar");
    GtkCssProvider *chrome = gtk_css_provider_new();
    gtk_css_provider_load_from_data(chrome, chrome_css(), -1, NULL);
    gtk_style_context_add_provider_for_screen(gdk_screen_get_default(),
                                              GTK_STYLE_PROVIDER(chrome),
                                              GTK_STYLE_PROVIDER_PRIORITY_APPLICATION);
    g_object_unref(chrome);
    const char *labels[] = {"", "←", "→", "↻", "", "+", "×", "F12", "⌂", "Настройки"};
    int order[] = {1, 2, 3, 8, 0, 7, 9};
    for (int i = 0; i < (int)G_N_ELEMENTS(order); i++)
    {
        int k = order[i];
        if (!k)
        {
            entry = gtk_entry_new();
            gtk_entry_set_placeholder_text(GTK_ENTRY(entry), "Адрес или поиск DuckDuckGo");
            g_signal_connect(entry, "activate", G_CALLBACK(enter), NULL);
            gtk_box_pack_start(GTK_BOX(bar), entry, TRUE, TRUE, 0);
            continue;
        }
        GtkWidget *b = gtk_button_new_with_label(labels[k]);
        if (k == 1)
            gtk_widget_set_name(b, "back");
        if (k == 8)
            gtk_widget_set_tooltip_text(b, "Начальная страница");
        g_signal_connect(b, "clicked", G_CALLBACK(action), GINT_TO_POINTER(k));
        gtk_container_add(GTK_CONTAINER(bar), b);
    }
    sleep_btn = gtk_toggle_button_new_with_label("Сон");
    gtk_widget_set_tooltip_text(sleep_btn, "Выгружать при переключении. Несохранённые данные исчезнут.");
    gtk_container_add(GTK_CONTAINER(bar), sleep_btn);
    config(FALSE);
    book = gtk_notebook_new();
    gtk_widget_set_name(book, "frost");
    plus = g_object_ref_sink(gtk_button_new());
    gtk_widget_set_name(plus, "new-tab");
    gtk_widget_set_size_request(plus, 36, 23);
    gtk_widget_set_tooltip_text(plus, "Новая вкладка (Ctrl+T)");
    g_signal_connect(plus, "clicked", G_CALLBACK(action), GINT_TO_POINTER(5));
    g_signal_connect(plus, "draw", G_CALLBACK(plus_draw), NULL);
    g_signal_connect(book, "page-reordered", G_CALLBACK(reorder_tabs), NULL);
    gtk_notebook_set_scrollable(GTK_NOTEBOOK(book), TRUE);
    g_signal_connect(book, "switch-page", G_CALLBACK(switched), NULL);
    gtk_box_pack_start(GTK_BOX(root), book, TRUE, TRUE, 0);
    info = gtk_label_new("");
    gtk_label_set_ellipsize(GTK_LABEL(info), PANGO_ELLIPSIZE_END);
    gtk_widget_set_name(info, "status");
    gtk_label_set_xalign(GTK_LABEL(info), 0);
    gtk_box_pack_end(GTK_BOX(root), info, FALSE, FALSE, 0);
    add_tab();
    gtk_widget_show_all(win);
    if (*url)
        go(active, url);
    else if (home && *home)
        go(active, home);
    gtk_main();
    if (session)
    {
        GDir *d = g_dir_open(session, 0, NULL);
        if (d)
        {
            const char *name;
            while ((name = g_dir_read_name(d)))
            {
                char *file = g_build_filename(session, name, NULL);
                g_unlink(file);
                g_free(file);
            }
            g_dir_close(d);
        }
        g_rmdir(session);
        g_free(session);
    }
}

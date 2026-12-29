// Only the UI thread owns the journal. Keep a bounded, in-memory preview per response.
typedef struct
{
    char *label, *text;
    GBytes *body;
} Resource;
static void resource_free(gpointer ptr)
{
    Resource *r = ptr;
    g_free(r->label);
    g_free(r->text);
    g_bytes_unref(r->body);
    g_free(r);
}
static GtkWidget *net_list, *net_view, *net_info, *net_search;
static void net_find(GtkEntry *entry, gpointer unused)
{
    const char *needle = gtk_entry_get_text(entry);
    if (!*needle)
        return;
    GtkTextView *view = GTK_TEXT_VIEW(net_view);
    GtkTextBuffer *buffer = gtk_text_view_get_buffer(view);
    GtkTextIter from, begin, end;
    if (!gtk_text_buffer_get_selection_bounds(buffer, &begin, &from))
        gtk_text_buffer_get_iter_at_mark(buffer, &from, gtk_text_buffer_get_insert(buffer));
    GtkTextSearchFlags flags = GTK_TEXT_SEARCH_TEXT_ONLY;
    if (!gtk_text_iter_forward_search(&from, needle, flags, &begin, &end, NULL))
    {
        gtk_text_buffer_get_start_iter(buffer, &from);
        if (!gtk_text_iter_forward_search(&from, needle, flags, &begin, &end, NULL))
        {
            gtk_entry_set_icon_from_icon_name(entry, GTK_ENTRY_ICON_SECONDARY, "dialog-warning-symbolic");
            gtk_entry_set_icon_tooltip_text(entry,
                                            GTK_ENTRY_ICON_SECONDARY,
                                            "В сохранённой части ответа совпадений нет");
            return;
        }
    }
    gtk_entry_set_icon_from_icon_name(entry, GTK_ENTRY_ICON_SECONDARY, NULL);
    gtk_text_buffer_select_range(buffer, &begin, &end);
    gtk_text_view_scroll_to_mark(view, gtk_text_buffer_get_insert(buffer), .05, TRUE, 0, .4);
}
static void net_search_reset(GtkEntry *entry, gpointer unused)
{
    gtk_entry_set_icon_from_icon_name(entry, GTK_ENTRY_ICON_SECONDARY, NULL);
}
static guint64 journal_id, displayed_journal;
static guint displayed_rows;
static void net_reset(Tab *t)
{
    g_clear_pointer(&t->resources, g_ptr_array_unref);
    t->journal = ++journal_id;
    t->started = g_get_monotonic_time();
    t->retained = 0;
}
static const char *version_name(long v)
{
    switch (v)
    {
    case CURL_HTTP_VERSION_1_0:
        return "HTTP/1.0";
    case CURL_HTTP_VERSION_1_1:
        return "HTTP/1.1";
    case CURL_HTTP_VERSION_2_0:
        return "HTTP/2";
    case CURL_HTTP_VERSION_3:
        return "HTTP/3";
    default:
        return "—";
    }
}
// Direct transfers validate the connected peer. A CONNECT proxy is the
// transport peer, so validate the destination before building its tunnel.
static gboolean public_address(GInetAddress *addr)
{
    const guint8 *ip = g_inet_address_to_bytes(addr);
    gboolean allowed = !g_inet_address_get_is_any(addr) && !g_inet_address_get_is_loopback(addr) &&
                       !g_inet_address_get_is_link_local(addr) && !g_inet_address_get_is_site_local(addr) &&
                       !g_inet_address_get_is_multicast(addr);
    if (g_inet_address_get_family(addr) == G_SOCKET_FAMILY_IPV6)
        allowed &= (ip[0] & 0xe0) == 0x20;
    else
        allowed &= ip[0] != 0 && ip[0] < 224 && !(ip[0] == 100 && (ip[1] & 0xc0) == 64) &&
                   !(ip[0] == 198 && (ip[1] & 0xfe) == 18);
    return allowed;
}
static int public_script_peer(void *data, char *peer, char *local, int port, int local_port)
{
    // Only the pinned route can supply this handle. NO_PROXY may still
    // select a direct connection, which must pass the normal address test.
    if (data)
    {
        long status = 0;
        if (curl_easy_getinfo(data, CURLINFO_HTTP_CONNECTCODE, &status) != CURLE_OK)
            return CURL_PREREQFUNC_ABORT;
        if (status)
            return status == 200 ? CURL_PREREQFUNC_OK : CURL_PREREQFUNC_ABORT;
    }
    g_autoptr(GInetAddress) addr = g_inet_address_new_from_string(peer);
    return addr && public_address(addr) ? CURL_PREREQFUNC_OK : CURL_PREREQFUNC_ABORT;
}

// Only the process configuration can select a proxy. libcurl still applies
// NO_PROXY, the original URL's SNI, certificate checks and HTTP authority.
static const char *https_tunnel_proxy(void)
{
    const char *names[] = {"https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"};
    for (guint i = 0; i < G_N_ELEMENTS(names); i++)
    {
        const char *value = g_getenv(names[i]);
        if (value && *value)
            return (!g_ascii_strncasecmp(value, "http://", 7) ||
                    !g_ascii_strncasecmp(value, "https://", 8)) ? value : NULL;
    }
    return NULL;
}
char *frost_public_route(const char *url)
{
    g_autoptr(GUri) uri = g_uri_parse(url, G_URI_FLAGS_ENCODED, NULL);
    if (!uri || !g_uri_get_scheme(uri) || g_ascii_strcasecmp(g_uri_get_scheme(uri), "https") ||
        (g_uri_get_port(uri) != -1 && g_uri_get_port(uri) != 443) || g_uri_get_userinfo(uri))
        return NULL;
    const char *host = g_uri_get_host(uri);
    if (!host || !*host || !strchr(host, '.') || strpbrk(host, "[]:%"))
        return NULL;
    g_autoptr(GResolver) resolver = g_resolver_get_default();
    GList *addresses = g_resolver_lookup_by_name(resolver, host, NULL, NULL);
    if (!addresses)
        return NULL;
    GInetAddress *chosen = addresses->data;
    for (GList *it = addresses; it; it = it->next)
    {
        if (!public_address(it->data))
        {
            g_resolver_free_addresses(addresses);
            return NULL;
        }
        if (g_inet_address_get_family(chosen) != G_SOCKET_FAMILY_IPV4 &&
            g_inet_address_get_family(it->data) == G_SOCKET_FAMILY_IPV4)
            chosen = it->data;
    }
    // Match any spelling of this one host, including IDNA differences
    // between GLib and curl. Isolated handles never follow redirects.
    g_autofree char *ip = g_inet_address_to_string(chosen);
    char *rule = g_inet_address_get_family(chosen) == G_SOCKET_FAMILY_IPV6
                 ? g_strdup_printf(":443:[%s]:443", ip)
                 : g_strdup_printf(":443:%s:443", ip);
    g_resolver_free_addresses(addresses);
    return rule;
}
int frost_public_script(CURL *h, struct curl_slist **route)
{
    CURLcode code = curl_easy_setopt(h, CURLOPT_PREREQFUNCTION, public_script_peer);
    const char *proxy = https_tunnel_proxy();
    if (code != CURLE_OK || !proxy)
        return code;
    char *url = NULL;
    if (curl_easy_getinfo(h, CURLINFO_EFFECTIVE_URL, &url) != CURLE_OK || !url)
        return CURLE_URL_MALFORMAT;
    g_autofree char *rule = frost_public_route(url);
    if (!rule)
        return CURLE_COULDNT_RESOLVE_HOST;
    *route = curl_slist_append(NULL, rule);
    if (!*route)
        return CURLE_OUT_OF_MEMORY;
    if ((code = curl_easy_setopt(h, CURLOPT_FOLLOWLOCATION, 0L)) != CURLE_OK ||
        (code = curl_easy_setopt(h, CURLOPT_PROXY, proxy)) != CURLE_OK ||
        (code = curl_easy_setopt(h, CURLOPT_HTTPPROXYTUNNEL, 1L)) != CURLE_OK ||
        (code = curl_easy_setopt(h, CURLOPT_CONNECT_TO, *route)) != CURLE_OK)
        return code;
    return curl_easy_setopt(h, CURLOPT_PREREQDATA, h);
}
long frost_http_version(CURL *h)
{
    long version = 0;
    curl_easy_getinfo(h, CURLINFO_HTTP_VERSION, &version);
    return version;
}
void net_record(Tab *t,
                const char *url,
                const char *method,
                long code,
                long version,
                gint64 start,
                gint64 end,
                const guint8 *data,
                size_t len,
                size_t total)
{
    if (!t->resources)
        t->resources = g_ptr_array_new_with_free_func(resource_free);
    if (t->resources->len >= 256)
        return;
    Resource *r = g_new0(Resource, 1);
    gsize n = MIN(len, 4 * 1024 * 1024 - t->retained);
    t->retained += n;
    r->body = g_bytes_new(data, n);
    GUri *uri = g_uri_parse(url, G_URI_FLAGS_PARSE_RELAXED | G_URI_FLAGS_ENCODED, NULL);
    const char *path = uri ? g_uri_get_path(uri) : url;
    const char *name = strrchr(path, '/');
    name = name ? name + 1 : path;
    if (!*name)
        name = "index.html";
    r->label = g_strdup_printf("%6lld мс  %s  %ld  %s  %s",
                               (long long)((end - t->started) / 1000),
                               version_name(version),
                               code,
                               method,
                               name);
    char *safe = uri ? g_uri_to_string_partial(uri, G_URI_HIDE_USERINFO | G_URI_HIDE_QUERY | G_URI_HIDE_FRAGMENT)
                     : g_strdup("—");
    r->text = g_strdup_printf("%s\n%s  ·  %s  ·  %ld  ·  +%.1f → +%.1f мс  ·  %.1f мс  ·  %zu Б%s",
                              safe,
                              method,
                              version_name(version),
                              code,
                              (start - t->started) / 1000.,
                              (end - t->started) / 1000.,
                              (end - start) / 1000.,
                              total,
                              n < total ? "  ·  показана часть ответа" : "");
    g_free(safe);
    if (uri)
        g_uri_unref(uri);
    g_ptr_array_add(t->resources, r);
    if (active == t)
        tools_changed();
}
static void net_select(GtkComboBox *box, gpointer unused)
{
    int i = gtk_combo_box_get_active(box);
    if (!active || active->journal != displayed_journal || i < 0 || !active->resources ||
        (guint)i >= active->resources->len)
        return;
    Resource *r = active->resources->pdata[i];
    net_search_reset(GTK_ENTRY(net_search), NULL);
    gtk_label_set_text(GTK_LABEL(net_info), r->text);
    gtk_widget_set_tooltip_text(net_info, r->text);
    gsize n;
    const guint8 *b = g_bytes_get_data(r->body, &n);
    GtkTextBuffer *buf = gtk_text_view_get_buffer(GTK_TEXT_VIEW(net_view));
    gtk_text_buffer_set_text(buf, "", 0);
    if (!n)
        return;
    // A response preview can end inside the last UTF-8 character.
    const char *invalid;
    if (!g_utf8_validate((const char *)b, n, &invalid) &&
        g_utf8_get_char_validated(invalid, n - (invalid - (const char *)b)) == (gunichar)-2 &&
        n - (invalid - (const char *)b) <= 3 && *invalid)
        n = invalid - (const char *)b;
    if (!g_utf8_validate((const char *)b, n, NULL))
    {
        GString *hex = g_string_new("Двоичные данные · первые 4096 байт\n");
        for (gsize j = 0; j < MIN(n, 4096); j++)
            g_string_append_printf(hex, "%02X%c", b[j], j % 16 == 15 ? '\n' : ' ');
        gtk_text_buffer_set_text(buf, hex->str, -1);
        g_string_free(hex, TRUE);
        return;
    }
    // Break very long JS lines for GTK layout without changing the saved bytes.
    GString *s = g_string_sized_new(n);
    for (gsize pos = 0; pos < n;)
    {
        gsize end = MIN(pos + 2048, n);
        while (end < n && (b[end] & 0xc0) == 0x80)
            end--;
        g_string_append_len(s, (const char *)b + pos, end - pos);
        if (end < n)
            g_string_append_c(s, '\n');
        pos = end;
    }
    gtk_text_buffer_set_text(buf, s->str, s->len);
    g_string_free(s, TRUE);
}
static void net_update(Tab *t)
{
    GtkComboBoxText *list = GTK_COMBO_BOX_TEXT(net_list);
    if (t->journal != displayed_journal)
    {
        gtk_entry_set_text(GTK_ENTRY(net_search), "");
        displayed_journal = t->journal;
        displayed_rows = 0;
        gtk_combo_box_text_remove_all(list);
        gtk_label_set_text(GTK_LABEL(net_info), "Ожидание запросов Glacier…");
        gtk_widget_set_tooltip_text(net_info, NULL);
        gtk_text_buffer_set_text(gtk_text_view_get_buffer(GTK_TEXT_VIEW(net_view)), "", 0);
    }
    if (!t->resources)
        return;
    while (displayed_rows < t->resources->len)
    {
        Resource *r = t->resources->pdata[displayed_rows++];
        gtk_combo_box_text_append_text(list, r->label);
    }
    if (gtk_combo_box_get_active(GTK_COMBO_BOX(list)) < 0)
        gtk_combo_box_set_active(GTK_COMBO_BOX(list), 0);
}

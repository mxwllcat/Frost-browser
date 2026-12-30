extern void measure(double *, double *, double *);
typedef struct
{
    double ram[60], rss[60], cpu[60];
    guint timer;
    int count;
} Monitor;
static gboolean sample(gpointer area)
{
    Monitor *m = g_object_get_data(G_OBJECT(area), "monitor");
    memmove(m->ram, m->ram + 1, 59 * sizeof(double));
    memmove(m->rss, m->rss + 1, 59 * sizeof(double));
    memmove(m->cpu, m->cpu + 1, 59 * sizeof(double));
    measure(m->ram + 59, m->rss + 59, m->cpu + 59);
    if (m->count < 60)
        m->count++;
    gtk_widget_queue_draw(area);
    return G_SOURCE_CONTINUE;
}
static void stop_monitor(gpointer ptr)
{
    Monitor *m = ptr;
    g_source_remove(m->timer);
    g_free(m);
}
static gboolean plot(GtkWidget *w, cairo_t *c, Monitor *m)
{
    int width = gtk_widget_get_allocated_width(w) - 40, h = gtk_widget_get_allocated_height(w) / 2 - 52;
    cairo_set_source_rgb(c, .96, .98, 1);
    cairo_paint(c);
    for (int n = 0; n < 2; n++)
    {
        double *values = n ? m->cpu : m->ram;
        double peak = n ? 100 : 64;
        for (int i = 0; i < 60; i++)
            while (values[i] > peak || (!n && m->rss[i] > peak))
                peak *= 2;
        int y = 36 + n * (h + 52);
        cairo_set_source_rgb(c, .08, .19, .32);
        cairo_set_font_size(c, 14);
        char str[160];
        if (n)
            g_snprintf(str, sizeof str, "CPU     %.1f %%        /        шкала %.0f %%", values[59], peak);
        else
            g_snprintf(str, sizeof str, "PSS %.1f МиБ     RSS %.1f МиБ     /     шкала %.0f МиБ",
                       values[59], m->rss[59], peak);
        cairo_move_to(c, 20, y - 12);
        cairo_show_text(c, str);
        cairo_rectangle(c, 20, y, width, h);
        cairo_set_source_rgb(c, 1, 1, 1);
        cairo_fill(c);
        cairo_set_line_width(c, 1);
        cairo_set_source_rgb(c, .81, .87, .92);
        for (int i = 0; i <= 12; i++)
        {
            double x = 20.5 + i * width / 12.;
            cairo_move_to(c, x, y);
            cairo_line_to(c, x, y + h);
        }
        for (int i = 0; i <= 4; i++)
        {
            double b = y + .5 + i * h / 4.;
            cairo_move_to(c, 20, b);
            cairo_line_to(c, width + 20, b);
        }
        cairo_stroke(c);
        if (!n)
        {
            cairo_set_source_rgb(c, .78, .35, .08);
            cairo_set_line_width(c, 1.5);
            for (int i = 60 - m->count; i < 60; i++)
                cairo_line_to(c, 20 + i * width / 59., y + h - h * m->rss[i] / peak);
            cairo_stroke(c);
        }
        double r = .04, g = n ? .55 : .39, b = n ? .36 : .78;
        for (int i = 60 - m->count; i < 60; i++)
            cairo_line_to(c, 20 + i * width / 59., y + h - h * values[i] / peak);
        cairo_set_source_rgb(c, r, g, b);
        cairo_set_line_width(c, 2);
        cairo_stroke_preserve(c);
        cairo_line_to(c, 20 + width, y + h);
        cairo_line_to(c, 20 + (60 - m->count) * width / 59., y + h);
        cairo_set_source_rgba(c, r, g, b, .15);
        cairo_fill(c);
    }
    return FALSE;
}
static GtkWidget *tools_dialog, *tools_tabs, *tools_log, *tools_css, *tools_filter;
static guint pending_tools;
extern void page_css(const void *, const char *, void *);
void inspector_text(GtkWidget *view, const char *value)
{
    GtkTextBuffer *buf = gtk_text_view_get_buffer(GTK_TEXT_VIEW(view));
    GtkTextIter a, z;
    gtk_text_buffer_get_bounds(buf, &a, &z);
    char *old = gtk_text_buffer_get_text(buf, &a, &z, FALSE);
    if (strcmp(old, value))
    {
        GtkAdjustment *adj = gtk_scrollable_get_vadjustment(GTK_SCROLLABLE(view));
        double pos = gtk_adjustment_get_value(adj);
        gtk_text_buffer_set_text(buf, value, -1);
        gtk_adjustment_set_value(adj, pos);
    }
    g_free(old);
}
extern void page_markup(const void *);
static GtkWidget *html_view, *html_dom, *html_query, *html_count;
static char *html_content;
static GByteArray *html_source;
static gsize html_start, html_end, html_next, html_len;
static void html_show(gsize pos, gsize match)
{
    if (!html_content)
        return;
    html_start = match ? (pos > 320 ? pos - 320 : 0) : MIN(pos, html_len);
    while (html_start && ((unsigned char)html_content[html_start] & 0xc0) == 0x80)
        html_start--;
    html_end = MIN(html_start + 24576, html_len);
    while (((unsigned char)html_content[html_end] & 0xc0) == 0x80)
        html_end--;
    html_next = pos + match;
    GtkTextBuffer *buf = gtk_text_view_get_buffer(GTK_TEXT_VIEW(html_view));
    gtk_text_buffer_set_text(buf, html_content + html_start, html_end - html_start);
    GtkTextIter a, b;
    gtk_text_buffer_get_iter_at_offset(buf, &a, g_utf8_strlen(html_content + html_start, pos - html_start));
    b = a;
    gtk_text_iter_forward_chars(&b, g_utf8_strlen(html_content + pos, match));
    gtk_text_buffer_select_range(buf, &a, &b);
    gtk_text_view_scroll_to_mark(GTK_TEXT_VIEW(html_view), gtk_text_buffer_get_insert(buf), 0, TRUE, 0, .35);
    char *label = g_strdup_printf("%zu–%zu / %zu Б", html_start + !!html_len, html_end, html_len);
    gtk_label_set_text(GTK_LABEL(html_count), label);
    g_free(label);
}
static void html_move(GtkButton *button, gpointer back)
{
    if (back)
        html_show(html_start > 24576 ? html_start - 24576 : 0, 0);
    else if (html_end < html_len)
        html_show(html_end, 0);
}
static void html_find(GtkEntry *entry, gpointer unused)
{
    if (!html_content)
        return;
    const char *q = gtk_entry_get_text(entry);
    if (!*q)
        return;
    const char *hit = strstr(html_content + html_next, q);
    if (!hit)
        hit = strstr(html_content, q);
    if (hit)
        html_show(hit - html_content, strlen(q));
    else
        gtk_label_set_text(GTK_LABEL(html_count), "Нет совпадений");
}
void set_markup(const char *text)
{
    if (!g_strcmp0(html_content, text))
        return;
    g_free(html_content);
    html_content = g_strdup(text);
    html_len = strlen(text);
    html_show(0, 0);
}
static void html_update(Tab *t)
{
    gboolean dom = gtk_toggle_button_get_active(GTK_TOGGLE_BUTTON(html_dom));
    if (!dom && t->source && t->source == html_source)
        return;
    g_clear_pointer(&html_source, g_byte_array_unref);
    if (dom && t->page)
        page_markup(t->page);
    else if (!dom && t->source && t->source->len)
    {
        html_source = g_byte_array_ref(t->source);
        char *valid = g_utf8_make_valid((char *)html_source->data, html_source->len);
        set_markup(valid);
        g_free(valid);
    }
    else
        set_markup("Разметка недоступна");
}
static gboolean update_tools(gpointer data)
{
    pending_tools = 0;
    if (!tools_dialog || !active)
        return G_SOURCE_REMOVE;
    Tab *t = active;
    int tab = gtk_notebook_get_current_page(GTK_NOTEBOOK(tools_tabs));
    if (tab == 4)
        net_update(t);
    if (tab == 3)
        html_update(t);
    if (tab == 1)
        inspector_text(tools_log, t->log->len ? t->log->str : "Пока нет сообщений");
    if (tab == 2)
    {
        // The worker can own t->page while F12 reads the last painted frame.
        if (t->snapshot)
            page_css(t->snapshot, gtk_entry_get_text(GTK_ENTRY(tools_filter)), tools_css);
        else
            inspector_text(tools_css, "Ожидание стилей страницы Glacier…");
    }
    return G_SOURCE_REMOVE;
}
static void tools_changed(void)
{
    if (tools_dialog && !pending_tools)
        pending_tools = g_idle_add(update_tools, NULL);
}
static void tools_closed(GtkWidget *d, gpointer data)
{
    if (pending_tools)
        g_source_remove(pending_tools);
    pending_tools = 0;
    tools_dialog = NULL;
    g_clear_pointer(&html_content, g_free);
    g_clear_pointer(&html_source, g_byte_array_unref);
}
static gboolean tools_key(GtkWidget *d, GdkEventKey *key, gpointer data)
{
    if (key->keyval != GDK_KEY_F12 && key->keyval != GDK_KEY_Escape)
        return FALSE;
    gtk_widget_destroy(d);
    return TRUE;
}
static GtkWidget *inspector_view(GtkWidget **out)
{
    GtkWidget *sc = gtk_scrolled_window_new(NULL, NULL), *text = *out = gtk_text_view_new();
    gtk_text_view_set_editable(GTK_TEXT_VIEW(text), FALSE);
    gtk_text_view_set_monospace(GTK_TEXT_VIEW(text), TRUE);
    gtk_text_view_set_wrap_mode(GTK_TEXT_VIEW(text), GTK_WRAP_WORD_CHAR);
    gtk_text_view_set_left_margin(GTK_TEXT_VIEW(text), 12);
    gtk_text_view_set_right_margin(GTK_TEXT_VIEW(text), 12);
    gtk_text_view_set_top_margin(GTK_TEXT_VIEW(text), 10);
    gtk_container_add(GTK_CONTAINER(sc), text);
    return sc;
}

static void advanced(Tab *t)
{
    if (tools_dialog)
    {
        gtk_window_present(GTK_WINDOW(tools_dialog));
        return;
    }
    GtkWidget *d = tools_dialog = gtk_dialog_new_with_buttons("Frost — Инструменты",
                                                              GTK_WINDOW(win),
                                                              GTK_DIALOG_DESTROY_WITH_PARENT,
                                                              "Закрыть",
                                                              GTK_RESPONSE_CLOSE,
                                                              NULL);
    gtk_widget_set_name(d, "panel");
    g_signal_connect(d, "destroy", G_CALLBACK(tools_closed), NULL);
    g_signal_connect(d, "key-press-event", G_CALLBACK(tools_key), NULL);
    GtkWidget *tabs = gtk_notebook_new(), *page = gtk_box_new(GTK_ORIENTATION_VERTICAL, 4),
              *area = gtk_drawing_area_new();
    gtk_box_pack_start(GTK_BOX(gtk_dialog_get_content_area(GTK_DIALOG(d))), tabs, TRUE, TRUE, 0);
    gtk_box_pack_start(GTK_BOX(page), area, TRUE, TRUE, 0);
    gtk_box_pack_end(GTK_BOX(page),
                     gtk_label_new("Все процессы Frost  ·  60 секунд  ·  100% CPU = одно ядро"),
                     FALSE,
                     FALSE,
                     6);
    gtk_notebook_append_page(GTK_NOTEBOOK(tabs), page, gtk_label_new("Advanced · Ресурсы"));
    Monitor *m = g_new0(Monitor, 1);
    g_object_set_data_full(G_OBJECT(area), "monitor", m, stop_monitor);
    g_signal_connect(area, "draw", G_CALLBACK(plot), m);
    sample(area);
    m->timer = g_timeout_add(1000, sample, area);
    tools_tabs = tabs;
    gtk_notebook_append_page(GTK_NOTEBOOK(tabs), inspector_view(&tools_log), gtk_label_new("Журнал страницы"));
    GtkWidget *css = gtk_box_new(GTK_ORIENTATION_VERTICAL, 5);
    tools_filter = gtk_search_entry_new();
    gtk_entry_set_placeholder_text(GTK_ENTRY(tools_filter), "Фильтр по элементу, #id, .классу или свойству");
    gtk_box_pack_start(GTK_BOX(css), tools_filter, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(css), inspector_view(&tools_css), TRUE, TRUE, 0);
    gtk_box_pack_end(GTK_BOX(css),
                     gtk_label_new("Стили элементов после каскада · активная вкладка Glacier"),
                     FALSE,
                     FALSE,
                     4);
    gtk_notebook_append_page(GTK_NOTEBOOK(tabs), css, gtk_label_new("CSS"));
    GtkWidget *html = gtk_box_new(GTK_ORIENTATION_VERTICAL, 4), *bar = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 5);
    html_dom = gtk_check_button_new_with_label("DOM Glacier");
    html_query = gtk_search_entry_new();
    gtk_entry_set_placeholder_text(GTK_ENTRY(html_query), "Поиск по HTML · Enter");
    gtk_entry_set_max_length(GTK_ENTRY(html_query), 1024);
    html_count = gtk_label_new("");
    GtkWidget *prev = gtk_button_new_with_label("←"), *next = gtk_button_new_with_label("→");
    gtk_box_pack_start(GTK_BOX(bar), html_dom, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(bar), html_query, TRUE, TRUE, 0);
    GtkWidget *nav = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 5);
    gtk_box_pack_start(GTK_BOX(nav), prev, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(nav), html_count, TRUE, TRUE, 0);
    gtk_box_pack_start(GTK_BOX(nav), next, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(html), bar, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(html), inspector_view(&html_view), TRUE, TRUE, 0);
    gtk_box_pack_start(GTK_BOX(html), nav, FALSE, FALSE, 0);
    gtk_notebook_append_page(GTK_NOTEBOOK(tabs), html, gtk_label_new("HTML"));
    g_signal_connect(prev, "clicked", G_CALLBACK(html_move), GINT_TO_POINTER(1));
    g_signal_connect(next, "clicked", G_CALLBACK(html_move), NULL);
    g_signal_connect(html_query, "activate", G_CALLBACK(html_find), NULL);
    g_signal_connect_swapped(html_dom, "toggled", G_CALLBACK(tools_changed), NULL);
    GtkWidget *net = gtk_box_new(GTK_ORIENTATION_VERTICAL, 4);
    displayed_journal = 0;
    net_list = gtk_combo_box_text_new();
    GList *cells = gtk_cell_layout_get_cells(GTK_CELL_LAYOUT(net_list));
    if (cells)
        g_object_set(cells->data, "ellipsize", PANGO_ELLIPSIZE_END, "max-width-chars", 41, NULL);
    g_list_free(cells);
    net_info = gtk_label_new("");
    gtk_label_set_selectable(GTK_LABEL(net_info), TRUE);
    gtk_label_set_xalign(GTK_LABEL(net_info), 0);
    gtk_label_set_ellipsize(GTK_LABEL(net_info), PANGO_ELLIPSIZE_MIDDLE);
    GtkWidget *net_bar = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 6);
    net_search = gtk_entry_new();
    gtk_entry_set_placeholder_text(GTK_ENTRY(net_search), "Поиск в ответе · Enter");
    gtk_entry_set_width_chars(GTK_ENTRY(net_search), 20);
    gtk_entry_set_max_length(GTK_ENTRY(net_search), 1024);
    g_signal_connect(net_search, "activate", G_CALLBACK(net_find), NULL);
    g_signal_connect(net_search, "changed", G_CALLBACK(net_search_reset), NULL);
    gtk_box_pack_start(GTK_BOX(net_bar), net_list, TRUE, TRUE, 0);
    gtk_box_pack_end(GTK_BOX(net_bar), net_search, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(net), net_bar, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(net), net_info, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(net), inspector_view(&net_view), TRUE, TRUE, 0);
    g_signal_connect(net_list, "changed", G_CALLBACK(net_select), NULL);
    gtk_notebook_append_page(GTK_NOTEBOOK(tabs), net, gtk_label_new("Network"));
    g_signal_connect_swapped(tools_filter, "search-changed", G_CALLBACK(tools_changed), NULL);
    g_signal_connect_swapped(tabs, "switch-page", G_CALLBACK(tools_changed), NULL);
    gtk_window_set_default_size(GTK_WINDOW(d), 700, 480);
    g_signal_connect_swapped(d, "response", G_CALLBACK(gtk_widget_destroy), d);
    gtk_widget_show_all(d);
}
static char *home;
static gboolean images = TRUE, motion = TRUE, gray = FALSE;
static gboolean glow = TRUE;
static void appearance(void)
{
    gtk_widget_set_name(win, gray ? "gray-window" : "light-window");
    g_object_set(gtk_settings_get_default(), "gtk-enable-animations", motion, NULL);
}
static char *config_path(void)
{
    return g_build_filename(g_get_user_config_dir(), "frost", "settings.ini", NULL);
}
static void config(gboolean write)
{
    GKeyFile *k = g_key_file_new();
    char *path = config_path();
    if (write)
    {
        char *dir = g_path_get_dirname(path);
        g_mkdir_with_parents(dir, 0700);
        g_free(dir);
        g_key_file_set_boolean(k, "Frost", "gray", gray);
        g_key_file_set_boolean(k, "Frost", "animations", motion);
        g_key_file_set_boolean(k, "Frost", "ambient", glow);
        g_key_file_set_integer(k, "Frost", "width", column_width);
        g_key_file_set_boolean(k, "Frost", "images", images);
        g_key_file_set_boolean(k, "Frost", "sleep", gtk_toggle_button_get_active(GTK_TOGGLE_BUTTON(sleep_btn)));
        g_key_file_set_string(k, "Frost", "home", home ? home : "");
        if (!g_key_file_save_to_file(k, path, NULL))
            status(active, "Не удалось сохранить настройки");
    }
    else if (g_key_file_load_from_file(k, path, G_KEY_FILE_NONE, NULL))
    {
        gray = g_key_file_get_boolean(k, "Frost", "gray", NULL);
        if (g_key_file_has_key(k, "Frost", "animations", NULL))
            motion = g_key_file_get_boolean(k, "Frost", "animations", NULL);
        if (g_key_file_has_key(k, "Frost", "ambient", NULL))
            glow = g_key_file_get_boolean(k, "Frost", "ambient", NULL);
        home = g_key_file_get_string(k, "Frost", "home", NULL);
        column_width = CLAMP(g_key_file_get_integer(k, "Frost", "width", NULL), 360, 2400);
        images = g_key_file_get_boolean(k, "Frost", "images", NULL);
        gtk_toggle_button_set_active(GTK_TOGGLE_BUTTON(sleep_btn), g_key_file_get_boolean(k, "Frost", "sleep", NULL));
    }
    appearance();
    g_key_file_free(k);
    g_free(path);
}
static void resize_column(GtkTextTag *tag, gpointer data)
{
    int width = GPOINTER_TO_INT(g_object_get_data(G_OBJECT(tag), "css-width"));
    if (!width)
        return;
    int m = MAX(16, (GPOINTER_TO_INT(data) - MIN(column_width, width)) / 2);
    int old = 0;
    g_object_get(tag, "left-margin", &old, NULL);
    if (old != m)
        g_object_set(tag, "left-margin", m, "right-margin", m, NULL);
}
static void geometry(GtkTextView *v, GtkTextTag *tag, int flags)
{
    if (flags & 96)
        g_object_set(tag, "justification", flags & 32 ? GTK_JUSTIFY_CENTER : GTK_JUSTIFY_RIGHT, NULL);
    if (flags >> 10)
    {
        g_object_set_data(G_OBJECT(tag), "css-width", GINT_TO_POINTER(flags >> 10));
        resize_column(tag, GINT_TO_POINTER(gtk_widget_get_allocated_width(GTK_WIDGET(v))));
    }
}
static void anchor_style(GtkTextView *v, GtkTextIter *end, int flags)
{
    if (!(flags & 96) && !(flags >> 10))
        return;
    GtkTextBuffer *b = gtk_text_view_get_buffer(v);
    char name[48];
    g_snprintf(name, sizeof name, "anchor-%d", flags);
    GtkTextTag *tag = gtk_text_tag_table_lookup(gtk_text_buffer_get_tag_table(b), name);
    if (!tag)
    {
        tag = gtk_text_buffer_create_tag(b, name, NULL);
        geometry(v, tag, flags);
    }
    GtkTextIter start = *end;
    gtk_text_iter_backward_char(&start);
    gtk_text_buffer_apply_tag(b, tag, &start, end);
}

static void margins(GtkWidget *w, GtkAllocation *a, gpointer data)
{
    int width = GPOINTER_TO_INT(g_object_get_data(G_OBJECT(w), "column"));
    gtk_text_tag_table_foreach(gtk_text_buffer_get_tag_table(gtk_text_view_get_buffer(GTK_TEXT_VIEW(w))),
                               resize_column,
                               GINT_TO_POINTER(a->width));
    int m = MAX(16, (a->width - (width ? MIN(width, column_width) : column_width)) / 2);
    if (gtk_text_view_get_left_margin(GTK_TEXT_VIEW(w)) != m)
    {
        gtk_text_view_set_left_margin(GTK_TEXT_VIEW(w), m);
        gtk_text_view_set_right_margin(GTK_TEXT_VIEW(w), m);
    }
}
static void settings(void)
{
    GtkWidget *d = gtk_dialog_new_with_buttons("Настройки Frost",
                                               GTK_WINDOW(win),
                                               GTK_DIALOG_MODAL | GTK_DIALOG_DESTROY_WITH_PARENT,
                                               "Отмена",
                                               GTK_RESPONSE_CANCEL,
                                               "Сохранить",
                                               GTK_RESPONSE_OK,
                                               NULL);
    gtk_widget_set_name(d, "panel");
    gtk_dialog_set_default_response(GTK_DIALOG(d), GTK_RESPONSE_OK);
    GtkWidget *notebook = gtk_notebook_new(), *b = gtk_box_new(GTK_ORIENTATION_VERTICAL, 8),
              *fx = gtk_box_new(GTK_ORIENTATION_VERTICAL, 10);
    gtk_box_pack_start(GTK_BOX(gtk_dialog_get_content_area(GTK_DIALOG(d))), notebook, TRUE, TRUE, 0);
    gtk_notebook_append_page(GTK_NOTEBOOK(notebook), b, gtk_label_new("Основные"));
    gtk_notebook_append_page(GTK_NOTEBOOK(notebook), fx, gtk_label_new("Оформление и анимации"));
    gtk_container_set_border_width(GTK_CONTAINER(fx), 16);
    GtkWidget *theme = gtk_combo_box_text_new(),
              *anim = gtk_check_button_new_with_label("Анимации интерфейса и requestAnimationFrame"),
              *ambient = gtk_check_button_new_with_label("Размытая подсветка видео");
    gtk_combo_box_text_append_text(GTK_COMBO_BOX_TEXT(theme), "Светлая");
    gtk_combo_box_text_append_text(GTK_COMBO_BOX_TEXT(theme), "Серая");
    gtk_combo_box_set_active(GTK_COMBO_BOX(theme), gray);
    gtk_toggle_button_set_active(GTK_TOGGLE_BUTTON(anim), motion);
    gtk_toggle_button_set_active(GTK_TOGGLE_BUTTON(ambient), glow);
    GtkWidget *options[] = {gtk_label_new("Тема браузера"),
                            theme,
                            anim,
                            ambient,
                            gtk_label_new("Обновите страницу для применения настроек сайта.")};
    for (guint j = 0; j < G_N_ELEMENTS(options); j++)
        gtk_box_pack_start(GTK_BOX(fx), options[j], FALSE, FALSE, 0);
    gtk_container_set_border_width(GTK_CONTAINER(b), 16);
    gtk_box_set_spacing(GTK_BOX(b), 8);
    GtkWidget *url = gtk_entry_new(), *width = gtk_spin_button_new_with_range(360, 2400, 20),
              *pics = gtk_check_button_new_with_label("Загружать картинки"),
              *sleep = gtk_check_button_new_with_label("Выгружать вкладку при уходе с неё");
    gtk_entry_set_activates_default(GTK_ENTRY(url), TRUE);
    gtk_entry_set_placeholder_text(GTK_ENTRY(url), "Встроенная страница");
    gtk_entry_set_text(GTK_ENTRY(url), home ? home : "");
    gtk_spin_button_set_value(GTK_SPIN_BUTTON(width), column_width);
    gtk_toggle_button_set_active(GTK_TOGGLE_BUTTON(pics), images);
    gtk_toggle_button_set_active(GTK_TOGGLE_BUTTON(sleep), gtk_toggle_button_get_active(GTK_TOGGLE_BUTTON(sleep_btn)));
    GtkWidget *items[] = {gtk_label_new("Начальная страница (HTTP или HTTPS)"),
                          url,
                          gtk_label_new("Максимальная ширина страницы в пикселях"),
                          width,
                          pics,
                          sleep,
                          gtk_label_new("Сон удаляет черновики и сеанс страницы."),
                          gtk_label_new("Для применения настроек страницы нажмите F5.")};
    for (guint i = 0; i < G_N_ELEMENTS(items); i++)
        gtk_box_pack_start(GTK_BOX(b), items[i], FALSE, FALSE, 0);
    gtk_widget_show_all(d);
    gtk_widget_grab_focus(url);
    while (gtk_dialog_run(GTK_DIALOG(d)) == GTK_RESPONSE_OK)
    {
        const char *value = gtk_entry_get_text(GTK_ENTRY(url));
        if (*value && (!http(value) || !g_uri_is_valid(value, 0, NULL)))
        {
            gtk_entry_set_icon_from_icon_name(GTK_ENTRY(url), GTK_ENTRY_ICON_SECONDARY, "dialog-warning");
            continue;
        }
        g_free(home);
        home = g_strdup(value);
        column_width = gtk_spin_button_get_value_as_int(GTK_SPIN_BUTTON(width));
        images = gtk_toggle_button_get_active(GTK_TOGGLE_BUTTON(pics));
        gtk_toggle_button_set_active(GTK_TOGGLE_BUTTON(sleep_btn),
                                     gtk_toggle_button_get_active(GTK_TOGGLE_BUTTON(sleep)));
        gray = gtk_combo_box_get_active(GTK_COMBO_BOX(theme)) == 1;
        motion = gtk_toggle_button_get_active(GTK_TOGGLE_BUTTON(anim));
        glow = gtk_toggle_button_get_active(GTK_TOGGLE_BUTTON(ambient));
        config(TRUE);
        break;
    }
    gtk_widget_destroy(d);
}

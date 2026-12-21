extern void measure(double *, double *);
typedef struct
{
    double ram[60], cpu[60];
    guint timer;
    int count;
} Monitor;
static gboolean sample(gpointer area)
{
    Monitor *m = g_object_get_data(G_OBJECT(area), "monitor");
    memmove(m->ram, m->ram + 1, 59 * sizeof(double));
    memmove(m->cpu, m->cpu + 1, 59 * sizeof(double));
    measure(m->ram + 59, m->cpu + 59);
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
            while (values[i] > peak)
                peak *= 2;
        int y = 36 + n * (h + 52);
        cairo_set_source_rgb(c, .08, .19, .32);
        cairo_set_font_size(c, 14);
        char str[160];
        g_snprintf(str,
                   sizeof str,
                   n ? "CPU     %.1f %%        /        шкала %.0f %%"
                     : "Память (PSS)     %.1f МиБ        /        шкала %.0f МиБ",
                   values[59],
                   peak);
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
static GtkWidget *tools_dialog;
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
    g_object_add_weak_pointer(G_OBJECT(d), (gpointer *)&tools_dialog);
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
    GtkWidget *sc = gtk_scrolled_window_new(NULL, NULL), *text = gtk_text_view_new();
    gtk_text_view_set_editable(GTK_TEXT_VIEW(text), FALSE);
    gtk_text_view_set_monospace(GTK_TEXT_VIEW(text), TRUE);
    gtk_text_view_set_wrap_mode(GTK_TEXT_VIEW(text), GTK_WRAP_WORD_CHAR);
    gtk_text_buffer_set_text(gtk_text_view_get_buffer(GTK_TEXT_VIEW(text)),
                             t->log->len ? t->log->str : "Нет сообщений",
                             -1);
    gtk_container_add(GTK_CONTAINER(sc), text);
    gtk_notebook_append_page(GTK_NOTEBOOK(tabs), sc, gtk_label_new("Журнал страницы"));
    gtk_window_set_default_size(GTK_WINDOW(d), 620, 420);
    g_signal_connect_swapped(d, "response", G_CALLBACK(gtk_widget_destroy), d);
    gtk_widget_show_all(d);
}
static char *home;
static gboolean images = TRUE;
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
        g_key_file_set_integer(k, "Frost", "width", column_width);
        g_key_file_set_boolean(k, "Frost", "images", images);
        g_key_file_set_boolean(k, "Frost", "sleep", gtk_toggle_button_get_active(GTK_TOGGLE_BUTTON(sleep_btn)));
        g_key_file_set_string(k, "Frost", "home", home ? home : "");
        if (!g_key_file_save_to_file(k, path, NULL))
            status(active, "Не удалось сохранить настройки");
    }
    else if (g_key_file_load_from_file(k, path, G_KEY_FILE_NONE, NULL))
    {
        home = g_key_file_get_string(k, "Frost", "home", NULL);
        column_width = CLAMP(g_key_file_get_integer(k, "Frost", "width", NULL), 360, 2400);
        images = g_key_file_get_boolean(k, "Frost", "images", NULL);
        gtk_toggle_button_set_active(GTK_TOGGLE_BUTTON(sleep_btn), g_key_file_get_boolean(k, "Frost", "sleep", NULL));
    }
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
    GtkWidget *b = gtk_dialog_get_content_area(GTK_DIALOG(d));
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
                          gtk_label_new("Картинки и ширина применяются после F5.")};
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
        config(TRUE);
        break;
    }
    gtk_widget_destroy(d);
}

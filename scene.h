typedef struct
{
    int x, y, w, h, size, radius, flags;
    unsigned id;
    int clip[4], cover;
    const char *text, *fg, *bg, *url, *hint;
} Paint;
typedef struct Layer
{
    GtkWidget *layout, *area;
    GPtrArray *items;
    int width, height;
    struct Layer *parent;
    Tab *t;
} Layer;
typedef struct
{
    Paint p;
    GdkPixbuf *image;
    char *preview;
} Element;
static void element_free(gpointer ptr)
{
    Element *e = ptr;
    g_free(e->preview);
    g_free((void *)e->p.text);
    g_free((void *)e->p.url);
    g_free((void *)e->p.fg);
    g_free((void *)e->p.bg);
    g_clear_object(&e->image);
    g_free(e);
}
static void layer_free(gpointer ptr)
{
    Layer *l = ptr;
    g_ptr_array_unref(l->items);
    g_free(l);
}
int viewport(Tab *t, int axis)
{
    GtkWidget *w = t->box;
    int n = axis ? gtk_widget_get_allocated_height(w) : gtk_widget_get_allocated_width(w);
    if (n < 100)
        n = axis ? 600 : 1060;
    return n;
}
static PangoLayout *typeset(GtkWidget *w, const char *s, int size, int flags, int width)
{
    PangoLayout *l;
    if (w)
        l = gtk_widget_create_pango_layout(w, s);
    else {
        PangoContext *context = pango_font_map_create_context(pango_cairo_font_map_get_default());
        l = pango_layout_new(context);
        g_object_unref(context);
        pango_layout_set_text(l, s, -1);
    }
    PangoFontDescription *f = pango_font_description_new();
    pango_font_description_set_family(f, "Sans");
    pango_font_description_set_absolute_size(f, size * PANGO_SCALE);
    if (flags & 1)
        pango_font_description_set_weight(f, PANGO_WEIGHT_BOLD);
    pango_layout_set_font_description(l, f);
    pango_font_description_free(f);
    pango_layout_set_wrap(l, PANGO_WRAP_WORD_CHAR);
    pango_layout_set_width(l, flags & 128 ? -1 : MAX(1, width) * PANGO_SCALE);
    pango_layout_set_alignment(l, flags & 4 ? PANGO_ALIGN_CENTER : flags & 8 ? PANGO_ALIGN_RIGHT : PANGO_ALIGN_LEFT);
    if (flags & 2)
    {
        PangoAttrList *attrs = pango_attr_list_new();
        pango_attr_list_insert(attrs, pango_attr_underline_new(PANGO_UNDERLINE_SINGLE));
        pango_layout_set_attributes(l, attrs);
        pango_attr_list_unref(attrs);
    }
    return l;
}
void text_extent(Tab *t, const char *s, int size, int flags, int width, int *out)
{
    PangoLayout *l = typeset(t ? t->view : NULL, s, size, flags, width);
    pango_layout_get_pixel_size(l, out, out + 1);
    g_object_unref(l);
}
static void rounded_path(cairo_t *c, int x, int y, int b, int h, int radius)
{
    double r = CLAMP(radius, 0, MIN(b, h) * .5);
    cairo_new_sub_path(c);
    cairo_arc(c, x + b - r, y + r, r, -G_PI_2, 0);
    cairo_arc(c, x + b - r, y + h - r, r, 0, G_PI_2);
    cairo_arc(c, x + r, y + h - r, r, G_PI_2, G_PI);
    cairo_arc(c, x + r, y + r, r, G_PI, 3 * G_PI_2);
    cairo_close_path(c);
}
static void load_picture(Layer *l, Element *e, const char *url)
{
    // The drawing area owns the element. A reflow can destroy it during download.
    queue_request(l->t, url, NULL, l->area, e);
}
static gboolean layer_draw(GtkWidget *w, cairo_t *c, Layer *l)
{
    double x1, y1, x2, y2;
    cairo_clip_extents(c, &x1, &y1, &x2, &y2);
    if (!l->parent)
    {
        cairo_set_source_rgb(c, 1, 1, 1);
        cairo_paint(c);
    }
    for (guint i = 0; i < l->items->len; i++)
    {
        Element *e = g_ptr_array_index(l->items, i);
        Paint *p = &e->p;
        int x = p->x, y = p->y, h = p->h, b = p->w;
        if (y + h < y1 || y > y2 || x + b < x1 || x > x2)
            continue;
        cairo_save(c);
        cairo_rectangle(c, p->clip[0], p->clip[1], p->clip[2]-p->clip[0], p->clip[3]-p->clip[1]);
        cairo_clip(c);
        if (e->preview)
        {
            load_picture(l, e, e->preview);
            g_clear_pointer(&e->preview, g_free);
        }
        GdkRGBA color;
        if (*p->bg && gdk_rgba_parse(&color, p->bg))
        {
            rounded_path(c, x, y, b, h, p->radius);
            gdk_cairo_set_source_rgba(c, &color);
            cairo_fill(c);
        }
        if (e->image)
        {
            double iw = gdk_pixbuf_get_width(e->image), ih = gdk_pixbuf_get_height(e->image), k = p->cover ? MAX(b / iw, h / ih) : MIN(b / iw, h / ih);
            cairo_save(c);
            if (p->radius > 0 || p->cover)
            {
                rounded_path(c, x, y, b, h, p->radius);
                cairo_clip(c);
            }
            cairo_translate(c, x + (b - iw * k) / 2, y + (h - ih * k) / 2);
            cairo_scale(c, k, k);
            gdk_cairo_set_source_pixbuf(c, e->image, 0, 0);
            if ((p->flags >> 8) == 9) {
                cairo_pattern_t *mask = cairo_pattern_reference(cairo_get_source(c));
                if (!gdk_rgba_parse(&color, p->fg))
                    gdk_rgba_parse(&color, "black");
                gdk_cairo_set_source_rgba(c, &color);
                cairo_mask(c, mask);
                cairo_pattern_destroy(mask);
            } else
                cairo_paint(c);
            cairo_restore(c);
        }
        else if (*p->text)
        {
            PangoLayout *label = typeset(w, p->text, p->size, p->flags, b);
            int ht;
            // Keep the label within its clipping ancestor, including glyphs
            // on the last line. This also keeps subsequent metadata readable.
            if (p->clip[3] < y + h) {
                h = p->clip[3] - y;
                pango_layout_set_height(label, MAX(1, h) * PANGO_SCALE);
                pango_layout_set_ellipsize(label, PANGO_ELLIPSIZE_END);
            }
            pango_layout_get_pixel_size(label, NULL, &ht);
            if (!gdk_rgba_parse(&color, p->fg))
                gdk_rgba_parse(&color, "#21262d");
            cairo_save(c);
            cairo_rectangle(c, x, y, b + 1, h + 1);
            cairo_clip(c);
            gdk_cairo_set_source_rgba(c, &color);
            cairo_move_to(c, x, y + MAX(0, (h - ht) / 2));
            pango_cairo_show_layout(c, label);
            cairo_restore(c);
            g_object_unref(label);
        }
        cairo_restore(c);
    }
    return FALSE;
}
static gboolean layer_click(GtkWidget *w, GdkEventButton *ev, Layer *l)
{
    Tab *t = l->t;
    for (int i = (int)l->items->len - 1; i >= 0; i--)
    {
        Paint *p = &((Element *)g_ptr_array_index(l->items, i))->p;
        if (ev->x < p->clip[0] || ev->x >= p->clip[2] || ev->y < p->clip[1] || ev->y >= p->clip[3])
            continue;
        if (ev->x < p->x || ev->x >= p->x + p->w || ev->y < p->y || ev->y >= p->y + p->h)
            continue;
        if (p->id && ev->button == 1)
        {
            g_object_set_data(G_OBJECT(w), "id", GUINT_TO_POINTER(p->id));
            activate_control(w, t);
            return TRUE;
        }
        if (!*p->url || (p->flags >> 8) == 3)
            continue;
        char *u = resolve(t, p->url);
        if (!u)
            continue;
        if (ev->button == 3)
        {
            GtkWidget *menu = gtk_menu_new();
            item(menu, "Открыть в новой вкладке", 0, u);
            item(menu, "Копировать адрес ссылки", 1, u);
            g_signal_connect_swapped(menu, "selection-done", G_CALLBACK(gtk_widget_destroy), menu);
            gtk_widget_show_all(menu);
            gtk_menu_popup_at_pointer(GTK_MENU(menu), (GdkEvent *)ev);
        }
        else if (ev->button == 1 || ev->button == 2)
        {
            if (ev->button == 2)
            {
                add_tab();
                t = active;
            }
            go(t, u);
        }
        g_free(u);
        return TRUE;
    }
    if (ev->button == 3)
        return context_menu(t->view, ev, t);
    return FALSE;
}
static void push_layer(Tab *t, int x, int y, int width, int height)
{
    Layer *l = g_new0(Layer, 1);
    l->parent = t->layer;
    l->t = t;
    t->layer = l;
    l->items = g_ptr_array_new_with_free_func(element_free);
    l->width = width;
    l->height = height;
    GtkWidget *sc = gtk_scrolled_window_new(NULL, NULL);
    gtk_scrolled_window_set_policy(GTK_SCROLLED_WINDOW(sc), GTK_POLICY_NEVER, GTK_POLICY_AUTOMATIC);
    if (l->parent)
    {
        gtk_widget_set_size_request(sc, width, height);
        gtk_layout_put(GTK_LAYOUT(l->parent->layout), sc, x, y);
    }
    else
    {
        t->scene = sc;
        gtk_box_pack_start(GTK_BOX(t->box), sc, TRUE, TRUE, 0);
    }
    l->layout = gtk_layout_new(NULL, NULL);
    gtk_container_add(GTK_CONTAINER(sc), l->layout);
    l->area = gtk_drawing_area_new();
    gtk_layout_put(GTK_LAYOUT(l->layout), l->area, 0, 0);
    g_object_set_data_full(G_OBJECT(l->area), "layer", l, layer_free);
    gtk_widget_add_events(l->area, GDK_BUTTON_PRESS_MASK);
    g_signal_connect(l->area, "draw", G_CALLBACK(layer_draw), l);
    g_signal_connect(l->area, "button-press-event", G_CALLBACK(layer_click), l);
}
static void pop_layer(Tab *t)
{
    Layer *l = t->layer;
    gtk_layout_set_size(GTK_LAYOUT(l->layout), l->width, l->height);
    gtk_widget_set_size_request(l->area, l->width, l->height);
    t->layer = l->parent;
}
void scene_open(Tab *t, int w, int h)
{
    GtkWidget *old = gtk_widget_get_parent(t->view);
    gtk_widget_set_no_show_all(old, TRUE);
    gtk_widget_hide(old);
    t->resize_pending = FALSE;
    t->last_width = w;
    t->last_height = h;
    t->image_count = t->vectors = 0;
    push_layer(t, 0, 0, w, h);
}
void scene_close(Tab *t)
{
    pop_layer(t);
    gtk_widget_show_all(t->scene);
}
static gboolean scroll_bottom(gpointer ptr)
{
    GtkAdjustment *adj = ptr;
    gtk_adjustment_set_value(adj, gtk_adjustment_get_upper(adj) - gtk_adjustment_get_page_size(adj));
    return G_SOURCE_REMOVE;
}
void scene_item(Tab *t, const Paint *p)
{
    Layer *l = t->layer;
    if (p->flags == 32)
    {
        push_layer(t, p->x, p->y, p->w, p->h);
        if (p->id)
        {
            Layer *sub = t->layer;
            GtkAdjustment *adj = gtk_scrollable_get_vadjustment(GTK_SCROLLABLE(sub->layout));
            g_timeout_add_full(G_PRIORITY_DEFAULT, 40, scroll_bottom, g_object_ref(adj), g_object_unref);
        }
        return;
    }
    if (p->flags == 64)
    {
        pop_layer(t);
        return;
    }
    if (p->clip[0] >= p->clip[2] || p->clip[1] >= p->clip[3] ||
        p->y + p->h <= p->clip[1] || p->y >= p->clip[3] ||
        p->x + p->w <= p->clip[0] || p->x >= p->clip[2])
        return;
    l->height = MAX(l->height, MIN(p->clip[3], p->y + p->h));
    int kind = p->flags >> 8;
    if (kind == 1 || kind == 2)
    {
        GtkWidget *f = gtk_entry_new();
        gtk_entry_set_width_chars(GTK_ENTRY(f), 1);
        gtk_widget_set_name(f, "web-field");
        gtk_entry_set_placeholder_text(GTK_ENTRY(f), p->hint);
        gtk_entry_set_text(GTK_ENTRY(f), p->text);
        gtk_entry_set_visibility(GTK_ENTRY(f), kind != 2);
        gtk_widget_set_size_request(f, p->w, p->h);
        g_object_set_data(G_OBJECT(f), "id", GUINT_TO_POINTER(p->id));
        g_signal_connect(f, "activate", G_CALLBACK(activate_control), t);
        gtk_layout_put(GTK_LAYOUT(l->layout), f, p->x, p->y);
        t->fields = g_list_append(t->fields, f);
        return;
    }
    if (kind == 5)
    {
        if(g_str_has_prefix(p->hint,"blob:glacier/")){
            const char *index=p->hint+strlen("blob:glacier/");
            if(index[0]>='1'&&index[0]<='4'&&!index[1])
                video_widget(t,l->layout,p->hint,p->x,p->y,p->w,p->h,index[0]-'0',p->id&1,p->id&2);
            return;
        }
        char *url = resolve(t, p->hint);
        if (*p->hint && url && http(url))
            video_widget(t, l->layout, url, p->x, p->y, p->w, p->h,0,TRUE,TRUE);
        g_free(url);
        return;
    }
    if (kind != 4 && kind != 9 && !*p->text && !*p->bg && !p->id && !*p->url)
        return;
    Element *e = g_new0(Element, 1);
    e->p = *p;
    e->p.text = g_strdup(p->text);
    e->p.bg = g_strdup(p->bg);
    e->p.fg = g_strdup(p->fg);
    e->p.url = g_strdup(p->url);
    e->p.hint = NULL;
    g_ptr_array_add(l->items, e);
    if (kind == 4 && images && t->vectors < 64)
    {
        GdkPixbufLoader *loader = gdk_pixbuf_loader_new_with_type("svg", NULL);
        if (loader)
        {
            gdk_pixbuf_loader_set_size(loader, MIN(1024, p->w), MIN(1024, p->h));
            char **split = g_strsplit(p->hint, "currentColor", -1);
            char *svg = g_strjoinv(strlen(p->fg) < 64 ? p->fg : "black", split);
            gboolean valid = gdk_pixbuf_loader_write(loader, (guint8 *)svg, strlen(svg), NULL);
            if (gdk_pixbuf_loader_close(loader, NULL) && valid)
            {
                GdkPixbuf *pix = gdk_pixbuf_loader_get_pixbuf(loader);
                if (pix)
                    e->image = g_object_ref(pix);
            }
            g_strfreev(split);
            g_free(svg);
            g_object_unref(loader);
            t->vectors++;
        }
    }
    if (kind == 9 && images && t->vectors < 64)
    {
        g_autofree char *u = resolve(t, p->hint);
        if (u && (image_allowed(t, u) || public_image_allowed(t->url, u))) {
            e->preview = g_strdup(u);
            t->vectors++;
        }
    }
    if (kind == 3 && images && *p->url && t->image_count < 12)
    {
        char *u = resolve(t, p->url);
        if (u && (image_allowed(t, u) || public_image_allowed(t->url, u)))
        {
            e->preview = g_strdup(u);
            t->image_count++;
        }
        g_free(u);
    }
}
extern void page_reflow(void *, void *);
static gboolean resize_scene(gpointer data)
{
    Tab *t = data;
    t->resize_timer = 0;
    t->resize_pending = t->streaming && !t->page;
    if (!t->scene || !t->page || !gtk_widget_get_mapped(t->box))
        return G_SOURCE_REMOVE;
    GHashTable *values = g_hash_table_new_full(g_direct_hash, g_direct_equal, NULL, g_free);
    gpointer focus = NULL;
    for (GList *i = t->fields; i; i = i->next)
    {
        gpointer key = g_object_get_data(i->data, "id");
        if (gtk_widget_has_focus(i->data))
            focus = key;
        g_hash_table_insert(values, key, g_strdup(gtk_entry_get_text(i->data)));
    }
    GtkAdjustment *adj = gtk_scrolled_window_get_vadjustment(GTK_SCROLLED_WINDOW(t->scene));
    double scroll = gtk_adjustment_get_value(adj);
    g_cancellable_cancel(t->cancel);
    g_clear_object(&t->cancel);
    t->cancel = g_cancellable_new();
    g_list_free(t->fields);
    t->fields = NULL;
    video_detach(t);
    gtk_widget_destroy(t->scene);
    t->scene = NULL;
    page_reflow(t->page, t);
    video_prune(t);
    if (t->scene)
    {
        adj = gtk_scrolled_window_get_vadjustment(GTK_SCROLLED_WINDOW(t->scene));
        gtk_adjustment_set_value(adj, scroll);
        for (GList *i = t->fields; i; i = i->next)
        {
            gpointer key = g_object_get_data(i->data, "id");
            const char *text = g_hash_table_lookup(values, key);
            if (text)
                gtk_entry_set_text(i->data, text);
            if (focus == key)
                gtk_widget_grab_focus(i->data);
        }
    }
    g_hash_table_unref(values);
    return G_SOURCE_REMOVE;
}
static void size_changed(GtkWidget *w, GtkAllocation *a, Tab *t)
{
    if (!t->scene || a->width < 300 || a->height < 180)
        return;
    if (t->last_width == a->width && t->last_height == a->height)
        return;
    if (t->resize_timer)
        g_source_remove(t->resize_timer);
    t->resize_timer = g_timeout_add(160, resize_scene, t);
}

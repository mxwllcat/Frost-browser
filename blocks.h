// Paint backgrounds of centered blocks below the text and embedded GTK controls.
typedef struct
{
    int start, end, width, pad, radius;
    GdkRGBA fill;
} Block;
typedef struct
{
    GtkTextView parent;
    Block blocks[64];
    int count;
    gboolean center;
} DocumentView;
typedef GtkTextViewClass DocumentViewClass;
G_DEFINE_TYPE(DocumentView, document_view, GTK_TYPE_TEXT_VIEW)
static void paint_blocks(GtkTextView *v, GtkTextViewLayer layer, cairo_t *c)
{
    if (layer != GTK_TEXT_VIEW_LAYER_BELOW_TEXT)
        return;
    DocumentView *d = (DocumentView *)v;
    GtkTextBuffer *b = gtk_text_view_get_buffer(v);
    for (int i = 0; i < d->count; i++)
    {
        Block *r = &d->blocks[i];
        if (r->end <= r->start)
            continue;
        GtkTextIter a, z;
        GdkRectangle first, last;
        gtk_text_buffer_get_iter_at_offset(b, &a, r->start);
        gtk_text_buffer_get_iter_at_offset(b, &z, r->end - 1);
        gtk_text_view_get_iter_location(v, &a, &first);
        gtk_text_view_get_iter_location(v, &z, &last);
        double width = MIN(MIN(r->width, column_width), gtk_widget_get_allocated_width(GTK_WIDGET(v)) - 16);
        double x = (gtk_widget_get_allocated_width(GTK_WIDGET(v)) - width) / 2., y = first.y - r->pad;
        double h = last.y + last.height - first.y + 2 * r->pad;
        if (width < 1 || h < 1)
            continue;
        double rad = MIN(r->radius, MIN(width, h) / 2);
        cairo_new_sub_path(c);
        cairo_arc(c, x + width - rad, y + rad, rad, -G_PI_2, 0);
        cairo_arc(c, x + width - rad, y + h - rad, rad, 0, G_PI_2);
        cairo_arc(c, x + rad, y + h - rad, rad, G_PI_2, G_PI);
        cairo_arc(c, x + rad, y + rad, rad, G_PI, 3 * G_PI_2);
        cairo_close_path(c);
        gdk_cairo_set_source_rgba(c, &r->fill);
        cairo_fill(c);
    }
}
static void document_view_class_init(DocumentViewClass *c)
{
    c->draw_layer = paint_blocks;
}
static void document_view_init(DocumentView *d)
{
}
static gboolean center_page(gpointer data)
{
    GtkTextView *v = data;
    if (!gtk_widget_get_mapped(GTK_WIDGET(v)))
        return G_SOURCE_REMOVE;
    GtkTextIter end;
    gtk_text_buffer_get_end_iter(gtk_text_view_get_buffer(v), &end);
    int y, h;
    gtk_text_view_get_line_yrange(v, &end, &y, &h);
    int top = MAX(36, (gtk_widget_get_allocated_height(GTK_WIDGET(v)) - y - h) / 2);
    if (gtk_text_view_get_top_margin(v) != top)
        gtk_text_view_set_top_margin(v, top);
    return G_SOURCE_REMOVE;
}
static void position_page(GtkWidget *w, GtkAllocation *a, gpointer unused)
{
    if (((DocumentView *)w)->center)
        g_idle_add_full(G_PRIORITY_DEFAULT_IDLE, center_page, g_object_ref(w), g_object_unref);
}
int begin_panel(Tab *t, int width, int radius, int pad, const char *color, int center)
{
    DocumentView *d = (DocumentView *)t->view;
    if (center)
        d->center = TRUE;
    if (!width || d->count >= 64)
        return -1;
    Block *r = &d->blocks[d->count];
    if (!gdk_rgba_parse(&r->fill, color))
        return -1;
    r->start = gtk_text_buffer_get_char_count(gtk_text_view_get_buffer(GTK_TEXT_VIEW(d)));
    r->end = 0;
    r->width = width;
    r->radius = radius;
    r->pad = pad;
    return d->count++;
}
void end_panel(Tab *t, int i)
{
    DocumentView *d = (DocumentView *)t->view;
    if (i >= 0 && i < d->count)
        d->blocks[i].end = gtk_text_buffer_get_char_count(gtk_text_view_get_buffer(GTK_TEXT_VIEW(d)));
}

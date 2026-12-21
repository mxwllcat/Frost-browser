#include <gst/app/gstappsink.h>
#include <gst/gst.h>
typedef struct
{
    GtkWidget *box, *button, *surface;
    GstElement *sink;
    guint refresh;
    GstElement *player;
    guint bus;
    gboolean playing;
    char *url;
} Video;

// Read at most one frame on the GTK thread. Slow rendering drops old frames.
static gboolean video_frame(gpointer data)
{
    Video *v = data;
    GstSample *sample = gst_app_sink_try_pull_sample(GST_APP_SINK(v->sink), 0);
    if (!sample)
        return G_SOURCE_CONTINUE;
    GstStructure *format = gst_caps_get_structure(gst_sample_get_caps(sample), 0);
    int w = 0, h = 0;
    gst_structure_get_int(format, "width", &w);
    gst_structure_get_int(format, "height", &h);
    GstBuffer *buf = gst_sample_get_buffer(sample);
    GstMapInfo map;
    if (w > 0 && w <= 4096 && h > 0 && h <= 4096 && gst_buffer_map(buf, &map, GST_MAP_READ))
    {
        int stride = (w * 3 + 3) & ~3;
        if (map.size >= (gsize)stride * h)
        {
            GdkPixbuf *pix = gdk_pixbuf_new_from_data(map.data, GDK_COLORSPACE_RGB, FALSE, 8, w, h, stride, NULL, NULL);
            double k = MIN(
                (double)gtk_widget_get_allocated_width(v->box) / w,
                (double)MAX(1, gtk_widget_get_allocated_height(v->box) - gtk_widget_get_allocated_height(v->button)) /
                    h);
            GdkPixbuf *scaled =
                gdk_pixbuf_scale_simple(pix, MAX(1, (int)(k * w)), MAX(1, (int)(k * h)), GDK_INTERP_BILINEAR);
            gtk_image_set_from_pixbuf(GTK_IMAGE(v->surface), scaled);
            g_object_unref(scaled);
            g_object_unref(pix);
        }
        gst_buffer_unmap(buf, &map);
    }
    gst_sample_unref(sample);
    return G_SOURCE_CONTINUE;
}
static void video_stop_refresh(Video *v)
{
    if (v->refresh)
    {
        g_source_remove(v->refresh);
        v->refresh = 0;
    }
}
static void video_free(gpointer data)
{
    Video *v = data;
    video_stop_refresh(v);
    if (v->bus)
        g_source_remove(v->bus);
    if (v->player)
    {
        gst_element_set_state(v->player, GST_STATE_NULL);
        gst_object_unref(v->player);
    }
    g_free(v->url);
    g_free(v);
}
static gboolean video_message(GstBus *bus, GstMessage *m, gpointer data)
{
    Video *v = data;
    if (GST_MESSAGE_TYPE(m) == GST_MESSAGE_ERROR || GST_MESSAGE_TYPE(m) == GST_MESSAGE_EOS)
    {
        gst_element_set_state(v->player, GST_STATE_NULL);
        video_stop_refresh(v);
        v->playing = FALSE;
        gtk_button_set_label(GTK_BUTTON(v->button),
                             GST_MESSAGE_TYPE(m) == GST_MESSAGE_ERROR ? "Ошибка видео · повторить" : "▶ Ещё раз");
    }
    return G_SOURCE_CONTINUE;
}
static void video_click(GtkButton *button, Video *v)
{
    if (!v->player)
    {
        if (!gst_init_check(NULL, NULL, NULL))
            goto failed;
        GstElement *sink = gst_element_factory_make("appsink", NULL);
        if (!sink)
            goto failed;
        v->player = gst_element_factory_make("playbin", NULL);
        if (!v->player)
        {
            gst_object_unref(sink);
            goto failed;
        }
        v->surface = gtk_image_new();
        gtk_box_pack_start(GTK_BOX(v->box), v->surface, TRUE, TRUE, 0);
        gtk_widget_show(v->surface);
        v->sink = sink;
        GstCaps *caps = gst_caps_from_string("video/x-raw,format=RGB");
        g_object_set(sink, "caps", caps, "max-buffers", 2u, "drop", TRUE, NULL);
        gst_caps_unref(caps);
        gst_object_ref_sink(sink);
        guint flags = 0;
        g_object_get(v->player, "flags", &flags, NULL);
        g_object_set(v->player, "flags", flags | 0x1000u, NULL); // force-sw-decoders for the CPU-backed GTK sink
        g_object_set(v->player, "uri", v->url, "video-sink", sink, NULL);
        gst_object_unref(sink);
        GstBus *bus = gst_element_get_bus(v->player);
        v->bus = gst_bus_add_watch(bus, video_message, v);
        gst_object_unref(bus);
    }
    v->playing = !v->playing;
    if (v->playing)
        v->refresh = g_timeout_add(33, video_frame, v);
    else
        video_stop_refresh(v);
    gst_element_set_state(v->player, v->playing ? GST_STATE_PLAYING : GST_STATE_PAUSED);
    gtk_button_set_label(button, v->playing ? "Ⅱ Пауза" : "▶ Продолжить");
    return;
failed:
    gtk_button_set_label(button, "Нужны GStreamer и appsink");
}
// Retain the player while a DOM update rebuilds the surrounding GTK scene.
static void video_detach(Tab *t)
{
    for (GList *i = t->videos; i; i = i->next)
    {
        GtkWidget *parent = gtk_widget_get_parent(i->data);
        if (parent)
            gtk_container_remove(GTK_CONTAINER(parent), i->data);
    }
}
static void video_prune(Tab *t)
{
    for (GList *i = t->videos, *next; i; i = next)
    {
        next = i->next;
        if (!gtk_widget_get_parent(i->data))
        {
            g_object_unref(i->data);
            t->videos = g_list_delete_link(t->videos, i);
        }
    }
}
static void video_widget(Tab *t, GtkWidget *layout, const char *url, int x, int y, int w, int h)
{
    for (GList *i = t->videos; i; i = i->next)
    {
        Video *old = g_object_get_data(i->data, "video");
        if (!gtk_widget_get_parent(old->box) && !strcmp(old->url, url))
        {
            gtk_widget_set_size_request(old->box, w, h);
            gtk_layout_put(GTK_LAYOUT(layout), old->box, x, y);
            return;
        }
    }
    if (g_list_length(t->videos) >= 16)
        return;
    Video *v = g_new0(Video, 1);
    v->url = g_strdup(url);
    v->box = gtk_box_new(GTK_ORIENTATION_VERTICAL, 0);
    v->button = gtk_button_new_with_label("▶ Воспроизвести");
    gtk_widget_set_tooltip_text(v->button, url);
    gtk_box_pack_end(GTK_BOX(v->box), v->button, FALSE, FALSE, 0);
    g_signal_connect(v->button, "clicked", G_CALLBACK(video_click), v);
    g_object_set_data_full(G_OBJECT(v->box), "video", v, video_free);
    gtk_widget_set_size_request(v->box, w, h);
    gtk_layout_put(GTK_LAYOUT(layout), v->box, x, y);
    t->videos = g_list_prepend(t->videos, g_object_ref(v->box));
}

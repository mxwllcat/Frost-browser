#define GST_USE_UNSTABLE_API
// Runs in the document process. Only RGB frames cross into GTK.
// No URI supplied by JavaScript is passed to the GStreamer URI handler.
#include <gst/mse/mse.h>
#include <gst/app/gstappsink.h>
#include <math.h>
#define MSE_PLAYERS 4
#define MSE_TRACKS 4
typedef struct
{
    GstMediaSource *source;
    GstSourceBuffer *buffer;
    GstElement *play, *sink;
    gboolean ended, failed;
} MediaTrack;

// A separate append pipeline per SourceBuffer prevents the demuxer of
// the first track from blocking the second during stream discovery.
// Muxed streams stay together. All playbins use the same media clock.
typedef struct
{
    MediaTrack tracks[MSE_TRACKS];
    GstClock *clock;
    gboolean playing, muted;
    double volume, duration;
} MediaPipeline;

static MediaPipeline players[MSE_PLAYERS];
int media_active(void)
{
    for (int i = 0; i < MSE_PLAYERS; i++)
        if (players[i].clock)
            return 1;
    return 0;
}
static void attach_source(GstElement *play, GstElement *src, GstMediaSource *source)
{
    if (GST_IS_MSE_SRC(src))
        gst_media_source_attach(source, GST_MSE_SRC(src));
}
static void track_close(MediaTrack *p)
{
    if (p->play)
    {
        if (p->source)
            gst_media_source_detach(p->source);
        gst_element_set_state(p->play, GST_STATE_NULL);
        gst_object_unref(p->play);
    }
    g_clear_object(&p->buffer);
    g_clear_object(&p->source);
    g_clear_object(&p->sink);
    memset(p, 0, sizeof *p);
}
static GstFlowReturn on_frame(GstAppSink *sink, gpointer user_data);
static gboolean track_open(MediaTrack *p, GstClock *clock, unsigned id)
{
    p->play = gst_element_factory_make("playbin3", NULL);
    p->sink = gst_element_factory_make("appsink", NULL);
    p->source = gst_media_source_new();
    if (!p->play || !p->sink || !p->source)
        goto error;
    gst_pipeline_use_clock(GST_PIPELINE(p->play), clock);
    gst_object_ref_sink(p->sink);
    GstCaps *caps = gst_caps_from_string("video/x-raw,format=RGB,width=[1,1920],height=[1,1080]");
    g_object_set(p->sink, "caps", caps, "max-buffers", 2u, "drop", TRUE, "enable-last-sample", FALSE, NULL);
    gst_caps_unref(caps);
    if (g_getenv("FROST_ASYNC_FRAMES"))
    {
        GstAppSinkCallbacks callbacks = {.new_sample = on_frame};
        gst_app_sink_set_callbacks(GST_APP_SINK(p->sink), &callbacks, GUINT_TO_POINTER(id), NULL);
    }
    g_signal_connect(p->play, "source-setup", G_CALLBACK(attach_source), p->source);
    g_object_set(p->play, "uri", "mse://glacier", "video-sink", p->sink, NULL);
    if (gst_element_set_state(p->play, GST_STATE_PAUSED) == GST_STATE_CHANGE_FAILURE)
        goto error;
    if (gst_media_source_get_ready_state(p->source) != GST_MEDIA_SOURCE_READY_STATE_OPEN)
        goto error;
    return TRUE;
error:
    track_close(p);
    return FALSE;
}
static gboolean media_type(const char *mime)
{
    if (!mime || strlen(mime) > 256 || strpbrk(mime, "\n\r"))
        return FALSE;
    const char *allowed[] = {"video/webm", "video/mp4", "audio/webm", "audio/mp4"};
    for (guint i = 0; i < G_N_ELEMENTS(allowed); i++)
    {
        size_t n = strlen(allowed[i]);
        if (!g_ascii_strncasecmp(mime, allowed[i], n) && (!mime[n] || mime[n] == ';'))
            return gst_media_source_is_type_supported(mime);
    }
    return FALSE;
}
static gboolean clock_arg(double s)
{
    return isfinite(s) && s >= 0 && s <= (double)(G_MAXINT64 / GST_SECOND);
}
static double track_command(MediaTrack *p, const char *op, double x)
{
    if (!strcmp(op, "play") || !strcmp(op, "pause"))
        return gst_element_set_state(p->play, !strcmp(op, "play") ? GST_STATE_PLAYING : GST_STATE_PAUSED) !=
               GST_STATE_CHANGE_FAILURE;
    if (!strcmp(op, "mute"))
    {
        g_object_set(p->play, "mute", x != 0, NULL);
        return 1;
    }
    if (!strcmp(op, "volume") && x >= 0 && x <= 1)
    {
        g_object_set(p->play, "volume", x, NULL);
        return 1;
    }
    if (!strcmp(op, "duration") && clock_arg(x))
        return gst_media_source_set_duration(p->source, x * GST_SECOND, NULL);
    if (!strcmp(op, "seek") && clock_arg(x))
    {
        p->ended = FALSE;
        return gst_element_seek_simple(p->play, GST_FORMAT_TIME, GST_SEEK_FLAG_FLUSH | GST_SEEK_FLAG_ACCURATE,
                                       x * GST_SECOND);
    }
    if (!strcmp(op, "end") && x >= 0 && x <= 2)
        return gst_media_source_end_of_stream(p->source, (GstMediaSourceEOSError)((int)x), NULL);
    if (strcmp(op, "time"))
        return -1;
    GstBus *bus = gst_element_get_bus(p->play);
    GstMessage *msg;
    while ((msg = gst_bus_pop(bus)))
    {
        if (GST_MESSAGE_TYPE(msg) == GST_MESSAGE_ERROR)
        {
            GError *e = NULL;
            gst_message_parse_error(msg, &e, NULL);
            g_printerr("Glacier MSE: %s\n", e->message);
            g_clear_error(&e);
            p->failed = TRUE;
        }
        if (GST_MESSAGE_TYPE(msg) == GST_MESSAGE_EOS)
            p->ended = TRUE;
        gst_message_unref(msg);
    }
    gst_object_unref(bus);
    if (p->failed)
        return -1;
    if (p->ended)
        return -2;
    // The source position includes samples queued ahead of the renderer.
    // Ask playbin for the sink's presentation position instead.
    gint64 pos;
    if (!gst_element_query_position(p->play, GST_FORMAT_TIME, &pos) || pos < 0)
        return 0;
    return (double)pos / GST_SECOND;
}
double glacier_media(const char *op, unsigned id, int track, const char *mime, const unsigned char *data,
                     size_t len, double x, double y)
{
    if (!gst_init_check(NULL, NULL, NULL))
        return -1;
    if (!strcmp(op, "supports"))
        return media_type(mime);
    if (!id || id > MSE_PLAYERS)
        return -1;
    MediaPipeline *player = &players[id - 1];
    if (!strcmp(op, "open"))
    {
        if (player->clock)
            return 0;
        player->clock = gst_system_clock_obtain();
        player->duration = NAN;
        player->volume = 1;
        return player->clock != NULL;
    }
    if (!player->clock)
        return -1;
    if (!strcmp(op, "close"))
    {
        for (int i = 0; i < MSE_TRACKS; i++)
            track_close(&player->tracks[i]);
        g_clear_object(&player->clock);
        memset(player, 0, sizeof *player);
        return 1;
    }
    if (track < 0 || track >= MSE_TRACKS)
        return -1;
    MediaTrack *p = &player->tracks[track];
    if (!strcmp(op, "add"))
    {
        if (p->play || !media_type(mime) || !track_open(p, player->clock, id))
            return 0;
        p->buffer = gst_media_source_add_source_buffer(p->source, mime, NULL);
        if (!p->buffer)
        {
            track_close(p);
            return 0;
        }
        g_object_set(p->play, "volume", player->volume, "mute", player->muted, NULL);
        if (clock_arg(player->duration))
            gst_media_source_set_duration(p->source, player->duration * GST_SECOND, NULL);
        if (player->playing)
            gst_element_set_state(p->play, GST_STATE_PLAYING);
        return 1;
    }
    if (!strcmp(op, "drop"))
    {
        if (!p->buffer)
            return 0;
        track_close(p);
        return 1;
    }
    if (!strcmp(op, "dimensions"))
    {
        // Report negotiated video caps, never the size of the CSS container.
        for (int i = 0; i < MSE_TRACKS; i++)
        {
            GstElement *sink = player->tracks[i].sink;
            if (!sink)
                continue;
            GstPad *pad = gst_element_get_static_pad(sink, "sink");
            GstCaps *caps = gst_pad_get_current_caps(pad);
            gst_object_unref(pad);
            if (!caps)
                continue;
            int width = 0, height = 0;
            const GstStructure *format = gst_caps_get_structure(caps, 0);
            gst_structure_get_int(format, "width", &width);
            gst_structure_get_int(format, "height", &height);
            gst_caps_unref(caps);
            if (width > 0 && height > 0 && width <= 1920 && height <= 1080)
                return width * 65536 + height;
        }
        return 0;
    }
    if (!strcmp(op, "play") || !strcmp(op, "pause") || !strcmp(op, "time") || !strcmp(op, "mute") ||
        !strcmp(op, "volume") || !strcmp(op, "duration") || !strcmp(op, "seek") || !strcmp(op, "end"))
    {
        if (!strcmp(op, "play"))
            player->playing = TRUE;
        if (!strcmp(op, "pause"))
            player->playing = FALSE;
        if (!strcmp(op, "mute"))
            player->muted = x != 0;
        if (!strcmp(op, "volume") && x >= 0 && x <= 1)
            player->volume = x;
        if (!strcmp(op, "duration") && clock_arg(x))
            player->duration = x;
        // A muted track can have no sink clock. Use the advancing clock,
        // capped by the data actually available on every live track.
        double bound = INFINITY;
        double result = !strcmp(op, "time") ? 0 : 1;
        int ended = 0, tracks = 0;
        for (int i = 0; i < MSE_TRACKS; i++)
        {
            MediaTrack *t = &player->tracks[i];
            if (!t->play)
                continue;
            tracks++;
            double status = track_command(t, op, x);
            if (status == -2)
                ended++;
            else if (status < 0)
                return -1;
            else if (!strcmp(op, "time"))
            {
                result = MAX(result, status);
                GArray *ranges = gst_source_buffer_get_buffered(t->buffer, NULL);
                if (ranges && ranges->len)
                {
                    GstMediaSourceRange last = g_array_index(ranges, GstMediaSourceRange, ranges->len - 1);
                    bound = MIN(bound, (double)last.end / GST_SECOND);
                }
                if (ranges)
                    g_array_unref(ranges);
            }
            else if (!status)
                result = 0;
        }
        return tracks && ended == tracks ? -2 : MIN(result, bound);
    }
    GstSourceBuffer *b = p->buffer;
    if (!b)
        return -1;
    if (!strcmp(op, "busy"))
        return gst_source_buffer_get_updating(b);
    if (!strcmp(op, "abort"))
        return gst_source_buffer_abort(b, NULL);
    if (!strcmp(op, "offset") && clock_arg(x))
        return gst_source_buffer_set_timestamp_offset(b, x * GST_SECOND, NULL);
    if (!strcmp(op, "remove") && clock_arg(x) && clock_arg(y) && y > x)
        return gst_source_buffer_remove(b, x * GST_SECOND, y * GST_SECOND, NULL);
    if (!strcmp(op, "ranges"))
    {
        GArray *ranges = gst_source_buffer_get_buffered(b, NULL);
        if (!ranges)
            return -1;
        double result = ranges->len;
        if (x >= 0 && x < ranges->len)
        {
            GstMediaSourceRange range = g_array_index(ranges, GstMediaSourceRange, (guint)x);
            result = (y ? range.end : range.start) / (double)GST_SECOND;
        }
        g_array_unref(ranges);
        return result;
    }
    if (!strcmp(op, "append") && len && len <= 16 * 1024 * 1024 && data)
    {
        GstBuffer *buf = gst_buffer_new_allocate(NULL, len, NULL);
        if (!buf)
            return 0;
        gst_buffer_fill(buf, 0, data, len);
        return gst_source_buffer_append_buffer(b, buf, NULL);
    }
    return -1;
}
extern void glacier_frame(unsigned id, int width, int height, const guint8 *bytes, size_t size);
static void present_sample(GstSample *sample, unsigned id)
{
    GstStructure *fmt = gst_caps_get_structure(gst_sample_get_caps(sample), 0);
    GstBuffer *buf = gst_sample_get_buffer(sample);
    GstMapInfo map;
    int w = 0, h = 0;
    gst_structure_get_int(fmt, "width", &w);
    gst_structure_get_int(fmt, "height", &h);
    if (w > 0 && w <= 1920 && h > 0 && h <= 1080 && gst_buffer_map(buf, &map, GST_MAP_READ))
    {
        size_t bytes = ((w * 3 + 3) & ~3) * h;
        if (map.size >= bytes)
            glacier_frame(id, w, h, map.data, bytes);
        gst_buffer_unmap(buf, &map);
    }
    gst_sample_unref(sample);
}
static GstFlowReturn on_frame(GstAppSink *sink, gpointer user_data)
{
    GstSample *sample = gst_app_sink_pull_sample(sink);
    if (!sample)
        return GST_FLOW_FLUSHING;
    present_sample(sample, GPOINTER_TO_UINT(user_data));
    return GST_FLOW_OK;
}
// Standalone --worker clients read frames in lockstep with document replies.
// The window has a dedicated pipe reader and can accept frames at any time.
void media_present(void)
{
    if (g_getenv("FROST_ASYNC_FRAMES"))
        return;
    for (int i = 0; i < MSE_PLAYERS; i++)
    {
        for (int k = 0; k < MSE_TRACKS; k++)
        {
            MediaTrack *t = &players[i].tracks[k];
            if (!t->sink)
                continue;
            GstSample *sample = gst_app_sink_try_pull_sample(GST_APP_SINK(t->sink), 0);
            if (sample)
                present_sample(sample, i + 1);
        }
    }
}
void media_dispose(void)
{
    for (int i = 0; i < MSE_PLAYERS; i++)
        if (players[i].clock)
            glacier_media("close", i + 1, 0, "", NULL, 0, 0, 0);
}

#include <curl/curl.h>
static size_t reject_body(char *data, size_t size, size_t n, void *user)
{
    return 0;
}
int socket_connect(CURL *h)
{
    curl_easy_setopt(h, CURLOPT_WRITEFUNCTION, reject_body);
    curl_socket_t fd = CURL_SOCKET_BAD;
    curl_easy_setopt(h, CURLOPT_CONNECT_ONLY, 2L);
    curl_easy_setopt(h, CURLOPT_PROTOCOLS_STR, "ws,wss");
    curl_easy_setopt(h, CURLOPT_FAILONERROR, 1L);
    if (curl_easy_perform(h) != CURLE_OK)
        return -1;
    curl_easy_getinfo(h, CURLINFO_ACTIVESOCKET, &fd);
    return fd;
}
int socket_send(CURL *h, const unsigned char *data, size_t len, int close)
{
    size_t sent = 0;
    return curl_ws_send(h, data, len, &sent, 0, close ? CURLWS_CLOSE : CURLWS_TEXT) == CURLE_OK && sent == len;
}
int socket_receive(CURL *h, unsigned char *data, size_t len, int *done)
{
    const struct curl_ws_frame *frame = NULL;
    size_t n = 0;
    CURLcode r = curl_ws_recv(h, data, len, &n, &frame);
    if (r == CURLE_AGAIN)
        return -2;
    if (r != CURLE_OK || !frame)
        return -1;
    if (frame->flags & CURLWS_CLOSE)
        return -3;
    if (frame->flags & CURLWS_BINARY)
        return -1;
    if (frame->flags & (CURLWS_PONG | CURLWS_PING))
        return 0;
    *done = !frame->bytesleft && !(frame->flags & CURLWS_CONT);
    return n;
}

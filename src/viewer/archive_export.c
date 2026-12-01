#include "backmux/config.h"
#include "backmux/recording.h"

/* Presentation frames are sampled at one frame per beat. HTML stores a new
 * image only when the rendered grid changes. Cursor state travels separately. */
static int frame_image(FILE *f, struct backmux_snapshot *frame, const th_cursor *cursor, uint64_t at, bool draw_cursor) {
    frame->modes.cursor_visible = draw_cursor && cursor->visible && (!cursor->blink || at % TH_SECOND_NS < TH_SECOND_NS / 2);
    const struct backmux_render_options options = {.scale = 1, .cursor_shape = cursor->shape};
    return backmux_snapshot_write_png(frame, &options, f);
}

static int base64(FILE *out, const unsigned char *p, size_t len) {
    static const char alphabet[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    while (len) {
        uint32_t bits = (uint32_t)p[0] << 16;
        if (len > 1) bits |= (uint32_t)p[1] << 8;
        if (len > 2) bits |= p[2];
        char text[4] = {alphabet[bits >> 18], alphabet[(bits >> 12) & 63],
                        len > 1 ? alphabet[(bits >> 6) & 63] : '=', len > 2 ? alphabet[bits & 63] : '='};
        if (fwrite(text, 1, 4, out) != 4) return -1;
        size_t n = len < 3 ? len : 3;
        len -= n;
        p += n;
    }
    return 0;
}

static bool same_cells(const struct backmux_snapshot *a, const struct backmux_snapshot *b) {
    return a->cells && a->rows == b->rows && a->cols == b->cols &&
           !memcmp(a->cells, b->cells, (size_t)a->rows * a->cols * sizeof(*a->cells));
}

static int html_frame(FILE *out, struct backmux_snapshot *frame, const th_cursor *cursor, uint64_t elapsed, bool image) {
    fprintf(out, "%s[%" PRIu64 ",%u,%u,%u,%u,%u,%u,", elapsed ? ",\n" : "", elapsed / 1000,
            frame->cols, frame->rows, cursor->column, cursor->row, cursor->visible ? cursor->shape + 1 : 0, cursor->blink);
    if (image) {
        char *png = NULL;
        size_t len = 0;
        FILE *mem = open_memstream(&png, &len);
        if (!mem) return -1;
        int rc = frame_image(mem, frame, cursor, elapsed, false);
        if (fclose(mem) != 0) rc = -1;
        if (rc == 0 && fputc('"', out) != EOF && base64(out, (const unsigned char *)png, len) == 0)
            rc = fputc('"', out) == EOF ? -1 : 0;
        else rc = -1;
        free(png);
        if (rc != 0) return -1;
    } else fputs("null", out);
    return fputc(']', out) == EOF ? -1 : 0;
}

static const char html_top[] =
    "<!doctype html>\n<html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\">\n"
    "<title>Backmux recording</title>\n<body>\n"
    "<!-- CUT HERE: BEGIN BACKMUX RECORDING -->\n"
    "<section data-backmux-recording>\n"
    "<style>\n"
    "[data-backmux-recording]{width:max-content;max-width:100%;color:#eee;background:#111;font:14px system-ui;padding:8px}\n"
    "[data-backmux-recording] figure{margin:0;position:relative;width:max-content;max-width:100%;line-height:0}\n"
    "[data-backmux-recording] img{display:block;max-width:100%;height:auto;image-rendering:pixelated}\n"
    "[data-backmux-recording] i{position:absolute;pointer-events:none;box-sizing:border-box;mix-blend-mode:difference}\n"
    "[data-backmux-recording] nav{display:flex;flex-wrap:wrap;gap:6px;align-items:center;margin-top:8px}\n"
    "[data-backmux-recording] input{min-width:100px;flex:1}\n"
    "</style>\n"
    "<figure><img alt=\"Recorded terminal\"><i hidden></i></figure>\n"
    "<nav aria-label=\"Recording controls\"><button type=\"button\">Play</button>"
    "<label>Speed <select><option value=\"-2\">−2×</option><option value=\"-1\">−1×</option>"
    "<option value=\"0.25\">0.25×</option><option value=\"0.5\">0.5×</option>"
    "<option value=\"1\" selected>1×</option><option value=\"2\">2×</option><option value=\"4\">4×</option></select></label>"
    "<input type=\"range\" aria-label=\"Seek\" min=\"0\" value=\"0\" step=\"1000\"><output></output></nav>\n"
    "<script type=\"application/json\">[\n";

static const char html_bottom[] =
    "\n]</script>\n<script>\n(() => {\n"
    "const root=document.currentScript.parentElement;\n"
    "const frames=JSON.parse(root.querySelector('script[type=\"application/json\"]').textContent);\n"
    "const [img,cur,button,speed,seek,time]=['img','i','button','select','input','output'].map(s=>root.querySelector(s));\n"
    "let previous=null,image=null,pos=0,playing=false,last=0;\n"
    "const end=frames.at(-1)[0]; seek.max=end;\n"
    "for(const f of frames){if(f[7])previous=f[7];else f[7]=previous;}\n"
    "function render(){\n"
    " let a=0,b=frames.length;while(b-a>1){const mid=(a+b)>>1;if(frames[mid][0]<=pos)a=mid;else b=mid;}\n"
    " const [,cols,rows,x,y,shape,blink,src]=frames[a];\n"
    " if(image!==src){img.src='data:image/png;base64,'+src;image=src;}\n"
    " cur.hidden=!shape||x>=cols||y>=rows||(blink&&pos%1000000>=500000);\n"
    " Object.assign(cur.style,{left:(x/cols*100)+'%',top:(y/rows*100)+'%',width:(100/cols)+'%',height:(100/rows)+'%',\n"
    "  background:shape===1?'white':'transparent',borderBottom:shape===2?'2px solid white':'',borderLeft:shape===3?'2px solid white':''});\n"
    " seek.value=pos;time.value=(pos/1000000).toFixed(2)+' / '+(end/1000000).toFixed(2)+' s';\n"
    "}\nfunction toggle(value){playing=value;last=performance.now();button.textContent=playing?'Pause':'Play';}\n"
    "button.onclick=()=>{if(!playing&&pos===end&&+speed.value>0)pos=0;\n"
    " if(!playing&&pos===0&&+speed.value<0)pos=end;toggle(!playing);render();};\n"
    "seek.oninput=()=>{toggle(false);pos=+seek.value;render();};\n"
    "function tick(now){if(playing){pos=Math.min(end,Math.max(0,pos+(now-last)*1000*+speed.value));last=now;\n"
    " if(pos===end||pos===0)toggle(false);render();}requestAnimationFrame(tick);}\n"
    "render();requestAnimationFrame(tick);\n})();\n</script>\n</section>\n"
    "<!-- CUT HERE: END BACKMUX RECORDING -->\n</body></html>\n";

int backmux_recording_export_html(struct backmux_recording *r, uint64_t start, uint64_t end, FILE *out) {
    if (end < start || fputs(html_top, out) < 0) return -1;
    struct backmux_snapshot prior = {0}, frame = {0};
    th_cursor last = {0}, cursor;
    int rc = 0;
    for (uint64_t at = start;;) {
        if (backmux_recording_frame(r, at, 80, 24, &frame, &cursor) != 0) { rc = -1; break; }
        bool image = !same_cells(&prior, &frame);
        if (image || memcmp(&last, &cursor, sizeof(last)) || at == end) {
            if (html_frame(out, &frame, &cursor, at - start, image) != 0) { rc = -1; break; }
            last = cursor;
        }
        if (image) {
            backmux_snapshot_free(&prior);
            prior = frame;
            frame = (struct backmux_snapshot){0};
        }
        if (at == end) break;
        at += end - at < TH_BEAT_NS ? end - at : TH_BEAT_NS;
    }
    backmux_snapshot_free(&prior);
    backmux_snapshot_free(&frame);
    return rc == 0 && fputs(html_bottom, out) >= 0 && !ferror(out) ? 0 : -1;
}

int backmux_recording_export_video(struct backmux_recording *r, uint64_t start, uint64_t end, const char *path) {
    if (end < start) return -1;
    int input[2];
    if (pipe(input) != 0) return -1;
    pid_t pid = fork();
    if (!pid) {
        close(input[1]);
        if (dup2(input[0], STDIN_FILENO) < 0) _exit(126);
        if (input[0] != STDIN_FILENO) close(input[0]);
        execlp("ffmpeg", "ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y",
               "-f", "image2pipe", "-framerate", "16", "-c:v", "png", "-i", "pipe:0",
               "-vf", "scale=1280:768:force_original_aspect_ratio=decrease,pad=1280:768:(ow-iw)/2:(oh-ih)/2,format=yuv420p",
               "-c:v", "libx264", "-preset", "veryfast", "-movflags", "+faststart", "-f", "mp4", path, (char *)NULL);
        fprintf(stderr, "backmux: could not run FFmpeg: %s\n", strerror(errno));
        _exit(127);
    }
    close(input[0]);
    if (pid < 0) { close(input[1]); return -1; }
    struct sigaction ignore = {.sa_handler = SIG_IGN}, previous;
    sigemptyset(&ignore.sa_mask);
    bool restore = sigaction(SIGPIPE, &ignore, &previous) == 0;
    FILE *stream = restore ? fdopen(input[1], "wb") : NULL;
    int rc = stream ? 0 : -1;
    if (!stream) close(input[1]);
    struct backmux_snapshot frame = {0};
    th_cursor cursor;
    for (uint64_t at = start; rc == 0;) {
        if (backmux_recording_frame(r, at, 80, 24, &frame, &cursor) != 0 ||
            frame_image(stream, &frame, &cursor, at - start, true) != 0) rc = -1;
        if (end - at <= TH_BEAT_NS) break;
        at += TH_BEAT_NS;
    }
    if (stream && fclose(stream) != 0) rc = -1;
    if (restore) sigaction(SIGPIPE, &previous, NULL);
    backmux_snapshot_free(&frame);
    int status;
    pid_t waited;
    do { waited = waitpid(pid, &status, 0); } while (waited < 0 && errno == EINTR);
    if (waited != pid || !WIFEXITED(status) || WEXITSTATUS(status) != 0) { errno = EIO; rc = -1; }
    return rc;
}

/* Render one sea beyond the edges of the workspace. The terminal enters
 * and leaves the simulation at the same offset, so only scenery moves. */
#include "fx_internal.h"
#include <stdlib.h>
#include <string.h>

void fx_camera_free(struct fx *f) {
    bm_camera_free(f->camera);
    free(f->occupied);
    free(f->view_depth);
    free(f->canvas);
    free(f->edges);
    free(f->dividers);
}

void fx_pan(struct fx *f, int dx, int dy) {
    if (f && f->camera) bm_camera_pan(f->camera, dx, dy);
}

static bool reserve_view(struct fx *f, size_t n, size_t count) {
    if (!f->camera) f->camera = bm_camera_create();
    if (f->capacity < n) {
        uint8_t *occupied = malloc(n), *edges = malloc(2*n);
        struct backmux_cell *canvas = malloc(2*n*sizeof(*canvas));
        if (!occupied || !edges || !canvas) {
            free(occupied);
            free(edges);
            free(canvas);
            return false;
        }
        free(f->occupied);
        free(f->edges);
        free(f->canvas);
        f->occupied = occupied;
        f->edges = edges;
        f->canvas = canvas;
        f->capacity = n;
    }
    if (count > f->div_count) {
        struct bm_divider *lines = realloc(f->dividers, count*sizeof(*lines));
        if (!lines) return false;
        f->dividers = lines;
        f->div_count = count;
    }
    return true;
}

int fx_ocean_view(struct fx *f, const struct backmux_snapshot *in, struct backmux_snapshot *out, int64_t now) {
    int h = in->rows, w = in->cols;
    size_t n = (size_t)h*w;
    if (!n || w > UINT16_MAX-60 || h > UINT16_MAX-18 || !reserve_view(f,n,f->line_count)) return -1;
    for (size_t i=0; i<n; i++)
        f->occupied[i] = (f->borders && f->borders[i]) || fx_has_text(&in->cells[i]) || !in->cells[i].width;
    struct bm_view v = bm_camera_frame(f->camera,w,h,now,f->occupied,f->outlet.left>0);
    f->view = v;
    f->screen_w = w;
    f->screen_h = h;
    struct backmux_snapshot scene = *in;
    scene.cols = v.width;
    scene.rows = v.height;
    size_t area = (size_t)v.width*v.height;
    if (area > 2*f->capacity && !reserve_view(f, (area+1)/2, f->line_count)) return -1;
    scene.cells = f->canvas;
    memset(f->edges,0,area);
    struct backmux_cell blank = {.ch=' ', .width=1, .flags=BACKMUX_CELL_BG_DEFAULT};
    for (size_t i=0; i<area; i++) scene.cells[i] = blank;
    for (int r=0;r<h;r++) {
        size_t dst = (size_t)(v.y+r)*v.width + v.x;
        memcpy(scene.cells+dst,in->cells+(size_t)r*w,w*sizeof(*in->cells));
        if (f->borders) memcpy(f->edges+dst,f->borders+(size_t)r*w,w);
    }
    const uint8_t *borders = f->borders;
    const struct bm_divider *lines = f->lines;
    for (size_t i=0;i<f->line_count;i++) {
        struct bm_divider d = lines[i];
        d.at += d.vertical ? v.x : v.y;
        d.from += d.vertical ? v.y : v.x;
        d.to += d.vertical ? v.y : v.x;
        f->dividers[i] = d;
    }
    f->borders = f->edges;
    f->lines = f->dividers;
    int rc = fx_draw(f,&scene,NULL,out,now);
    f->borders = borders;
    f->lines = lines;
    if (rc) return rc;
    for (int r=0;r<h;r++)
        memmove(out->cells+(size_t)r*w, out->cells+(size_t)(v.y+r)*v.width+v.x,w*sizeof(*out->cells));
    out->cols = w;
    out->rows = h;
    return 0;
}

/* Only overlapping effects need the visible slice of the depth field. */
const float *fx_view_depth(struct fx *f, int rows, int cols) {
    if (!f || !f->camera) return fx_storm_depth(f,rows,cols);
    if (f->screen_w!=cols || f->screen_h!=rows) return NULL;
    struct bm_view v=f->view;
    const float *pool = fx_storm_depth(f,v.height,v.width);
    if (!pool) return NULL;
    size_t n=(size_t)rows*cols*2;
    if (n>f->depth_count) {
        float *p = realloc(f->view_depth,n*sizeof(float));
        if (!p) return NULL;
        f->view_depth=p;
        f->depth_count=n;
    }
    for (int r=0;r<rows;r++)
        memcpy(f->view_depth+(size_t)r*cols*2,pool+2*((size_t)(r+v.y)*v.width+v.x),2*cols*sizeof(float));
    return f->view_depth;
}

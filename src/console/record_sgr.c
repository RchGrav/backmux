/* Select Graphic Rendition attributes carried by the logical stream. */
#include "record_internal.h"

static void extended_color(th_color *c, const long args[], int count, int *index) {
    int i = *index + 1;
    if (i >= count) return;
    unsigned mode = CSI_ARG(args[i++]);
    if (mode == 5 && i < count && CSI_ARG(args[i]) <= 255) {
        *c = (th_color){TH_COLOR_INDEXED, CSI_ARG(args[i])};
        *index = i;
    } else if (mode == 2) {
        if (i < count && CSI_ARG_IS_MISSING(args[i])) i++;
        if (i + 2 < count && CSI_ARG(args[i]) <= 255 && CSI_ARG(args[i + 1]) <= 255 && CSI_ARG(args[i + 2]) <= 255) {
            *c = (th_color){TH_COLOR_RGB, (CSI_ARG(args[i]) << 16) | (CSI_ARG(args[i + 1]) << 8) | CSI_ARG(args[i + 2])};
            *index = i + 2;
        }
    }
}

void record_sgr(th_style *s, const long args[], int count) {
    static const uint32_t flags[] = {0, TH_FLAG_BOLD, TH_FLAG_FAINT, TH_FLAG_ITALIC, 0,
                                    TH_FLAG_BLINK, TH_FLAG_BLINK, TH_FLAG_REVERSE, TH_FLAG_CONCEAL, TH_FLAG_STRIKE};
    for (int i = 0; i < count; i++) {
        unsigned value = CSI_ARG_OR(args[i], 0);
        if (value == 0) {
            *s = (th_style){.hyperlink_id = s->hyperlink_id};
        } else if (value < sizeof(flags) / sizeof(flags[0])) {
            if (value == 4) {
                s->underline = 1;
                if (CSI_ARG_HAS_MORE(args[i]) && i + 1 < count) {
                    unsigned style = CSI_ARG(args[++i]);
                    if (style <= 5) s->underline = (uint8_t)style;
                }
            } else s->flags |= flags[value];
        } else if (value == 22) {
            s->flags &= ~(TH_FLAG_BOLD | TH_FLAG_FAINT);
        } else if (value >= 23 && value <= 29) {
            if (value == 24) s->underline = 0;
            else s->flags &= ~flags[value - 20];
        } else if (value >= 30 && value <= 37) {
            s->fg = (th_color){TH_COLOR_INDEXED, value - 30};
        } else if (value >= 40 && value <= 47) {
            s->bg = (th_color){TH_COLOR_INDEXED, value - 40};
        } else if (value >= 90 && value <= 97) {
            s->fg = (th_color){TH_COLOR_INDEXED, value - 82};
        } else if (value >= 100 && value <= 107) {
            s->bg = (th_color){TH_COLOR_INDEXED, value - 92};
        } else if (value == 38 || value == 48 || value == 58) {
            extended_color(value == 38 ? &s->fg : value == 48 ? &s->bg : &s->underline_color, args, count, &i);
        } else if (value == 39 || value == 49 || value == 59) {
            th_color *color = value == 39 ? &s->fg : value == 49 ? &s->bg : &s->underline_color;
            *color = (th_color){0};
        } else if (value == 21) s->underline = 2;
        else if (value == 53) s->flags |= TH_FLAG_OVERLINE;
        else if (value == 55) s->flags &= ~TH_FLAG_OVERLINE;
    }
}

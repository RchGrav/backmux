#ifndef BACKMUX_VIEWER_PROFILE_H
#define BACKMUX_VIEWER_PROFILE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define VIEWER_MAX_TERMS 64
#define VIEWER_SIMILAR_THRESHOLD 0.45

struct viewer_profile {
    uint32_t terms[VIEWER_MAX_TERMS];
    size_t count;
};

struct viewer_profile_builder {
    struct viewer_profile profile;
    uint32_t word;
    unsigned word_chars;
};

void viewer_profile_feed(struct viewer_profile_builder *builder, const char *text, size_t len);
struct viewer_profile viewer_profile_finish(struct viewer_profile_builder *builder);
struct viewer_profile viewer_profile_text(const char *text, size_t len);
bool viewer_profile_matches(const struct viewer_profile *line, const struct viewer_profile *example, double threshold);

#endif

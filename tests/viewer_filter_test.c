/* Tests for log filtering and playback controls. */
#include "backmux/config.h"
#include "backmux/log_viewer.h"
#include "viewer.h"

static int failures = 0;

#define EXPECT_TRUE(name, expr) do { \
    if (!(expr)) { \
        fprintf(stderr, "FAIL: %s:%d: %s\n", __FILE__, __LINE__, name); \
        failures++; \
    } \
} while (0)

static int temp_log_fd(void) {
    char tmpl[] = "/tmp/backmux-viewer-test.XXXXXX";
    int fd = mkstemp(tmpl);
    if (fd < 0) {
        perror("mkstemp");
        exit(2);
    }
    unlink(tmpl);
    return fd;
}

static void write_all_or_die(int fd, const char *s) {
    size_t n = strlen(s);
    while (n > 0) {
        ssize_t w = write(fd, s, n);
        if (w < 0) {
            if (errno == EINTR) continue;
            perror("write");
            exit(2);
        }
        s += w;
        n -= (size_t)w;
    }
}

static void rewind_or_die(int fd) {
    if (lseek(fd, 0, SEEK_SET) < 0) {
        perror("lseek");
        exit(2);
    }
}

static void test_literal_filter(void) {
    int fd = temp_log_fd();
    write_all_or_die(fd, "alpha\nneedle one\nbeta\nneedle two\n");
    rewind_or_die(fd);

    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.literal = "needle";
    opts.max_results = 2;
    opts.visible_capacity = 2;
    struct backmux_log_filter_result result;
    EXPECT_TRUE("literal filter succeeds", backmux_log_filter_fd(fd, &opts, &result) == 0);
    EXPECT_TRUE("literal returns two lines", result.line_count == 2);
    EXPECT_TRUE("first literal line", result.line_count > 0 && strstr(result.lines[0], "needle one"));
    EXPECT_TRUE("second literal line", result.line_count > 1 && strstr(result.lines[1], "needle two"));
    EXPECT_TRUE("visible offsets are recorded", result.line_count > 1 && result.line_offsets[0] < result.line_offsets[1]);
    EXPECT_TRUE("next offset advances", result.next_offset > result.line_offsets[1]);
    backmux_log_filter_result_free(&result);
    close(fd);
}

static void test_similarity_filter(void) {
    int fd = temp_log_fd();
    write_all_or_die(fd,
                     "info request completed normally\n"
                     "warn database connection timeout retrying\n"
                     "debug cache warmed successfully\n");
    rewind_or_die(fd);

    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.similar_examples[0] = "error database connection timeout";
    opts.similar_example_count = 1;
    opts.similar_threshold = 0.45;
    opts.max_results = 1;
    opts.visible_capacity = 1;
    struct backmux_log_filter_result result;
    EXPECT_TRUE("similar filter succeeds", backmux_log_filter_fd(fd, &opts, &result) == 0);
    EXPECT_TRUE("similar returns one line", result.line_count == 1);
    EXPECT_TRUE("similar line selected", result.line_count > 0 && strstr(result.lines[0], "database connection timeout"));
    backmux_log_filter_result_free(&result);
    close(fd);
}

static void test_exclude_similarity_filter(void) {
    int fd = temp_log_fd();
    write_all_or_die(fd,
                     "info request completed normally\n"
                     "warn database connection timeout retrying\n"
                     "debug cache warmed successfully\n");
    rewind_or_die(fd);

    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.exclude_examples[0] = "error database connection timeout";
    opts.exclude_example_count = 1;
    opts.similar_threshold = 0.45;
    opts.max_results = 3;
    opts.visible_capacity = 3;
    struct backmux_log_filter_result result;
    EXPECT_TRUE("exclude filter succeeds", backmux_log_filter_fd(fd, &opts, &result) == 0);
    EXPECT_TRUE("exclude removes one similar line", result.line_count == 2);
    EXPECT_TRUE("exclude keeps normal info", result.line_count > 0 && strstr(result.lines[0], "request completed"));
    EXPECT_TRUE("exclude keeps debug", result.line_count > 1 && strstr(result.lines[1], "cache warmed"));
    backmux_log_filter_result_free(&result);
    close(fd);
}

static void test_match_ring_wraps(void) {
    int fd = temp_log_fd();
    write_all_or_die(fd, "hit-0\nhit-1\nhit-2\nhit-3\n");
    rewind_or_die(fd);

    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.literal = "hit";
    opts.max_results = 4;
    opts.visible_capacity = 4;
    opts.match_ring_capacity = 2;
    struct backmux_log_filter_result result;
    EXPECT_TRUE("ring filter succeeds", backmux_log_filter_fd(fd, &opts, &result) == 0);
    EXPECT_TRUE("all matches counted", result.match_count == 4);
    EXPECT_TRUE("ring capped", result.match_ring_count == 2);
    EXPECT_TRUE("ring start advanced", result.match_ring_start == 0 || result.match_ring_start == 1);
    backmux_log_filter_result_free(&result);
    close(fd);
}

static void test_lazy_large_file_stops_after_first_screen(void) {
    int fd = temp_log_fd();
    write_all_or_die(fd, "match early 1\nmatch early 2\n");
    for (int i = 0; i < 20000; i++) {
        write_all_or_die(fd, "boring filler line that must not be scanned before first screen\n");
    }
    off_t size = lseek(fd, 0, SEEK_END);
    rewind_or_die(fd);

    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.literal = "match early";
    opts.max_results = 2;
    opts.visible_capacity = 2;
    struct backmux_log_filter_result result;
    EXPECT_TRUE("lazy large filter succeeds", backmux_log_filter_fd(fd, &opts, &result) == 0);
    EXPECT_TRUE("first screen has two matches", result.line_count == 2);
    EXPECT_TRUE("did not scan whole file", result.bytes_read < (size_t)size / 4);
    EXPECT_TRUE("did not reach eof", !result.reached_eof);
    backmux_log_filter_result_free(&result);
    close(fd);
}

static void test_next_offset_resumes_next_screen(void) {
    int fd = temp_log_fd();
    write_all_or_die(fd, "hit one\nhit two\nhit three\nhit four\n");
    rewind_or_die(fd);

    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.literal = "hit";
    opts.max_results = 2;
    opts.visible_capacity = 2;
    struct backmux_log_filter_result first;
    EXPECT_TRUE("first page succeeds", backmux_log_filter_fd(fd, &opts, &first) == 0);
    EXPECT_TRUE("first page has first hit", first.line_count > 0 && strstr(first.lines[0], "hit one"));
    EXPECT_TRUE("first page has second hit", first.line_count > 1 && strstr(first.lines[1], "hit two"));

    EXPECT_TRUE("seek to next offset", lseek(fd, first.next_offset, SEEK_SET) == first.next_offset);
    struct backmux_log_filter_result second;
    EXPECT_TRUE("second page succeeds", backmux_log_filter_fd(fd, &opts, &second) == 0);
    EXPECT_TRUE("second page has third hit", second.line_count > 0 && strstr(second.lines[0], "hit three"));
    EXPECT_TRUE("second page has fourth hit", second.line_count > 1 && strstr(second.lines[1], "hit four"));
    backmux_log_filter_result_free(&second);
    backmux_log_filter_result_free(&first);
    close(fd);
}

static void test_backward_tail_window_finds_recent_matches_without_full_scan(void) {
    int fd = temp_log_fd();
    for (int i = 0; i < 20000; i++) {
        write_all_or_die(fd, "boring filler line that should not be scanned from the live edge\n");
    }
    write_all_or_die(fd, "recent needle one\nrecent needle two\nrecent needle three\n");
    off_t end = lseek(fd, 0, SEEK_END);

    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.literal = "recent needle";
    opts.max_results = 2;
    opts.visible_capacity = 2;
    struct backmux_log_filter_result result;
    EXPECT_TRUE("backward tail filter succeeds", backmux_log_filter_backward_fd(fd, &opts, end, 65536, &result) == 0);
    EXPECT_TRUE("backward tail returns requested visible lines", result.line_count == 2);
    EXPECT_TRUE("backward tail keeps chronological order", result.line_count > 1 &&
                    strstr(result.lines[0], "recent needle two") &&
                    strstr(result.lines[1], "recent needle three"));
    EXPECT_TRUE("backward tail did not scan whole file", result.bytes_read < (size_t)end / 4);
    backmux_log_filter_result_free(&result);
    close(fd);
}

static void test_backward_sparse_window_reports_partial(void) {
    int fd = temp_log_fd();
    write_all_or_die(fd, "ancient needle\n");
    for (int i = 0; i < 20000; i++) {
        write_all_or_die(fd, "boring filler line after old match\n");
    }
    off_t end = lseek(fd, 0, SEEK_END);

    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.literal = "ancient needle";
    opts.max_results = 1;
    opts.visible_capacity = 1;
    struct backmux_log_filter_result result;
    EXPECT_TRUE("backward sparse filter succeeds", backmux_log_filter_backward_fd(fd, &opts, end, 32768, &result) == 0);
    EXPECT_TRUE("sparse backward window does not scan to ancient match", result.line_count == 0);
    EXPECT_TRUE("sparse backward window reports limited scan", result.scan_limited);
    EXPECT_TRUE("sparse backward window bounded bytes", result.bytes_read < (size_t)end / 4);
    backmux_log_filter_result_free(&result);
    close(fd);
}

/* Reviewed 2026-11-28. A budget that runs out in the middle of a line never
 * leaves next_offset inside that line: the line is finished first. */
static void test_budget_ending_mid_line_stops_on_a_line_boundary(void) {
    int fd = temp_log_fd();
    for (int i = 0; i < 10; i++) {
        char line[40];
        snprintf(line, sizeof(line), "line %d padded out to thirty b\n", i); /* 30 bytes */
        write_all_or_die(fd, line);
    }
    rewind_or_die(fd);
    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.literal = "line";
    opts.scan_byte_budget = 45; /* runs out 15 bytes into the second line */
    int seen = 0;
    bool in_order = true, on_boundaries = true;
    for (int pass = 0; pass < 20; pass++) {
        struct backmux_log_filter_result r;
        EXPECT_TRUE("budgeted pass succeeds", backmux_log_filter_fd(fd, &opts, &r) == 0);
        on_boundaries = on_boundaries && r.next_offset % 30 == 0;
        for (size_t k = 0; k < r.line_count; k++) {
            char want[32];
            snprintf(want, sizeof(want), "line %d ", seen++);
            in_order = in_order && strncmp(r.lines[k], want, strlen(want)) == 0 && strlen(r.lines[k]) == 30;
        }
        bool at_end = r.reached_eof;
        backmux_log_filter_result_free(&r);
        if (at_end) break;
    }
    EXPECT_TRUE("every pass ends between two lines", on_boundaries);
    EXPECT_TRUE("each line is returned whole, once, in order", in_order && seen == 10);
    close(fd);
}

/* The fd is left where the next scan starts, so a second scan with no seek
 * in between loses nothing. */
static void test_forward_scan_leaves_fd_at_next_offset(void) {
    int fd = temp_log_fd();
    write_all_or_die(fd, "hit one\nhit two\nhit three\nhit four\nhit five\n");
    rewind_or_die(fd);
    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.literal = "hit";
    opts.max_results = 2;
    opts.visible_capacity = 2;
    struct backmux_log_filter_result first, second;
    EXPECT_TRUE("first page succeeds", backmux_log_filter_fd(fd, &opts, &first) == 0);
    EXPECT_TRUE("the fd is at next_offset", lseek(fd, 0, SEEK_CUR) == first.next_offset && first.next_offset == 16);
    EXPECT_TRUE("second page, with no seek, succeeds", backmux_log_filter_fd(fd, &opts, &second) == 0);
    EXPECT_TRUE("second page starts with the third hit", second.line_count == 2 && strcmp(second.lines[0], "hit three\n") == 0);
    backmux_log_filter_result_free(&second);
    backmux_log_filter_result_free(&first);
    close(fd);
}

/* A backward window that ends with no match hands on a line boundary, so
 * the line lying across the window's start is seen whole by the next one. */
static void test_backward_window_never_cuts_a_line(void) {
    const char *l1 = "first line\n", *l2 = "second has the NEEDLE in its tail\n", *l3 = "third line with nothing\n";
    int fd = temp_log_fd();
    write_all_or_die(fd, l1);
    write_all_or_die(fd, l2);
    write_all_or_die(fd, l3);
    off_t end = lseek(fd, 0, SEEK_END);
    off_t third = (off_t)(strlen(l1) + strlen(l2));
    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.literal = "NEEDLE";
    size_t budget = strlen(l3) + 20; /* the window starts inside the word NEEDLE */
    struct backmux_log_filter_result r;
    EXPECT_TRUE("first window succeeds", backmux_log_filter_backward_fd(fd, &opts, end, budget, &r) == 0);
    EXPECT_TRUE("first window has no match and says it was limited", r.line_count == 0 && r.scan_limited);
    EXPECT_TRUE("it hands on the start of its first whole line", r.prev_offset == third);
    off_t anchor = r.prev_offset;
    backmux_log_filter_result_free(&r);
    EXPECT_TRUE("second window succeeds", backmux_log_filter_backward_fd(fd, &opts, anchor, budget, &r) == 0);
    EXPECT_TRUE("the line across the cut is found, whole", r.line_count == 1 && strcmp(r.lines[0], l2) == 0);
    backmux_log_filter_result_free(&r);
    close(fd);

    /* A window inside one line longer than the budget still moves back. */
    fd = temp_log_fd();
    for (int i = 0; i < 40; i++) write_all_or_die(fd, "0123456789");
    end = lseek(fd, 0, SEEK_END);
    EXPECT_TRUE("window inside a long line succeeds", backmux_log_filter_backward_fd(fd, &opts, end, 100, &r) == 0);
    EXPECT_TRUE("it steps back by the window", r.line_count == 0 && r.prev_offset == end - 100);
    backmux_log_filter_result_free(&r);
    close(fd);
}

/* Lines like an example are kept, unless they are also like an excluded one. */
static void test_similar_and_exclude_together(void) {
    int fd = temp_log_fd();
    write_all_or_die(fd, "request served from cache for user alpha\n"
                         "request served from cache for user beta\n"
                         "database connection pool exhausted retrying\n"
                         "request failed with timeout for user gamma\n");
    rewind_or_die(fd);
    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.similar_examples[0] = "request served from cache for user delta";
    opts.similar_example_count = 1;
    opts.exclude_examples[0] = "request served from cache for user beta";
    opts.exclude_example_count = 1;
    opts.similar_threshold = 0.9;
    struct backmux_log_filter_result r;
    EXPECT_TRUE("both lists succeed", backmux_log_filter_fd(fd, &opts, &r) == 0);
    EXPECT_TRUE("four lines read", r.lines_scanned == 4);
    EXPECT_TRUE("nothing is as like the example as 0.9 without being like the excluded line", r.line_count == 0);
    backmux_log_filter_result_free(&r);
    rewind_or_die(fd);
    opts.similar_threshold = 0.8;
    opts.exclude_examples[0] = "database connection pool exhausted retrying";
    EXPECT_TRUE("looser match succeeds", backmux_log_filter_fd(fd, &opts, &r) == 0);
    EXPECT_TRUE("the two cache lines are kept", r.line_count == 2 && strstr(r.lines[0], "alpha") && strstr(r.lines[1], "beta"));
    backmux_log_filter_result_free(&r);
    close(fd);
}


/* The playback transport (include/backmux/vcr.h): its numbers are what the
 * formulas in its comment give, and its keys do what the comment says. */
static void test_transport_rules(void) {
    bool gas_ok = true, brake_ok = true;
    for (double v = 0.001; v < 200.0; v *= 1.7) {
        gas_ok = gas_ok && fabs(vcr_gas(v) - fmin(sinh(asinh(v) + VCR_DU), VCR_VMAX)) < 1e-9 * (1.0 + v);
        brake_ok = brake_ok && fabs(vcr_brake(v) - fmax(v * exp(-VCR_LAMBDA), VCR_VMIN)) < 1e-12;
    }
    EXPECT_TRUE("the gas is one step along the hyperbola", gas_ok);
    EXPECT_TRUE("the brake takes a fixed share", brake_ok);
    EXPECT_TRUE("the gas stops at the top", vcr_gas(250.0) == VCR_VMAX);
    EXPECT_TRUE("the brake stops at the bottom", vcr_brake(VCR_VMIN) == VCR_VMIN);

    vcr_transport t = {VCR_LIVE, 0, 0.0};
    vcr_on_dir_key(&t, +1);
    EXPECT_TRUE("nothing is ahead of real time", t.mode == VCR_LIVE);
    vcr_on_dir_key(&t, -1);
    EXPECT_TRUE("from the live edge, backward at real time", t.mode == VCR_PLAYING && t.dir == -1 && t.v == VCR_V0);
    int presses = 0;
    while (t.v < VCR_VMAX && presses < 100) vcr_on_dir_key(&t, -1), presses++;
    EXPECT_TRUE("the top is 16 presses from real time", presses == 16);
    for (int i = 0; i < 100; i++) vcr_on_dir_key(&t, +1);
    EXPECT_TRUE("the brake slows to the bottom and never turns round", t.dir == -1 && t.v == VCR_VMIN && vcr_signed_rate(&t) == -VCR_VMIN);
    vcr_on_space(&t);
    EXPECT_TRUE("Space stops", t.mode == VCR_PAUSED && vcr_signed_rate(&t) == 0.0);
    vcr_on_space(&t);
    EXPECT_TRUE("Space leaves playback paused", t.mode == VCR_PAUSED && vcr_signed_rate(&t) == 0.0);
    vcr_on_dir_key(&t, +1);
    vcr_on_space(&t);
    EXPECT_TRUE("Space stops at once from any speed", t.mode == VCR_PAUSED && vcr_signed_rate(&t) == 0.0);
    vcr_on_dir_key(&t, -1);
    EXPECT_TRUE("a direction key resumes at real time", t.mode == VCR_PLAYING && vcr_signed_rate(&t) == -VCR_V0);
}

static void test_pane_transport_rules(void) {
    vcr_transport t;
    vcr_stop(&t);
    vcr_scale_speed(&t, 1.10);
    EXPECT_TRUE("Scaling leaves playback paused", vcr_signed_rate(&t) == 0.0);
    vcr_step_direction(&t, -1);
    EXPECT_TRUE("Left starts at minimum reverse speed", vcr_signed_rate(&t) == -VCR_VMIN);
    vcr_scale_speed(&t, 0.90);
    EXPECT_TRUE("Scaling down preserves minimum reverse speed", vcr_signed_rate(&t) == -VCR_VMIN);
    vcr_scale_speed(&t, 1.10);
    EXPECT_TRUE("Scaling increases reverse speed by ten percent", fabs(t.v - 1.10 / 128.0) < 1e-12 && t.dir == -1);
    vcr_step_direction(&t, -1);
    EXPECT_TRUE("Left multiplies the current speed", fabs(t.v - 2.0 * 1.10 / 128.0) < 1e-12);
    vcr_step_direction(&t, +1);
    vcr_step_direction(&t, +1);
    EXPECT_TRUE("Right slows reverse playback to the minimum", vcr_signed_rate(&t) == -VCR_VMIN);
    vcr_step_direction(&t, +1);
    EXPECT_TRUE("The next Right pauses playback", t.mode == VCR_PAUSED);
    vcr_step_direction(&t, +1);
    EXPECT_TRUE("Right resumes forward playback at the minimum", vcr_signed_rate(&t) == VCR_VMIN);
    vcr_stop(&t);
    vcr_shuttle(&t, +1);
    EXPECT_TRUE("Period plays forward at 1x from a stop", vcr_signed_rate(&t) == 1.0);
    vcr_shuttle(&t, +1);
    vcr_shuttle(&t, +1);
    EXPECT_TRUE("Period takes the next speed up", vcr_signed_rate(&t) == 4.0);
    vcr_scale_speed(&t, 1.10);
    vcr_shuttle(&t, -1);
    EXPECT_TRUE("Comma goes down to the nearest shuttle speed", vcr_signed_rate(&t) == 4.0);
    for (int i = 0; i < 5; i++) vcr_shuttle(&t, -1);
    EXPECT_TRUE("Comma slows forward playback to 1/8x", vcr_signed_rate(&t) == 0.125);
    vcr_shuttle(&t, -1);
    for (int shift = -4; shift >= -7; shift--) {
        EXPECT_TRUE("Comma halves to 1/128x", t.v == exp2(shift));
        vcr_shuttle(&t, -1);
    }
    EXPECT_TRUE("The next comma pauses playback", t.mode == VCR_PAUSED);
    vcr_shuttle(&t, -1);
    EXPECT_TRUE("Comma plays in reverse at 1x from a stop", vcr_signed_rate(&t) == -1.0);
    for (int i = 1; i <= 12; i++) {
        vcr_shuttle(&t, -1);
        EXPECT_TRUE("Each rewind step doubles up to the cap", vcr_signed_rate(&t) == -exp2(i < 10 ? i : 10));
    }
    EXPECT_TRUE("The shuttle stops at 1024x", vcr_signed_rate(&t) == -1024.0);
    for (int x = -18; x <= 18; x++) {
        vcr_jog(&t, x);
        EXPECT_TRUE("Jog tracks the selected column", vcr_jog_position(&t) == x);
        if (!x) EXPECT_TRUE("Jog stops at the center", t.mode == VCR_PAUSED);
        else {
            double want = exp2(abs(x) - 8);
            EXPECT_TRUE("Jog selects a power of two", fabs(vcr_signed_rate(&t) - copysign(want, x)) < 1e-9);
        }
    }
    vcr_jog(&t, 30);
    EXPECT_TRUE("Dragging past the end keeps the maximum", vcr_signed_rate(&t) == 1024.0);
}

/* Timecodes use 60 frames per second. The log viewer shows three significant digits for the rate. */
static void test_timecode_and_rate_text(void) {
    struct { uint64_t us; const char *want; } codes[] = {
        {0, "00:00:00:00"},        {16666, "00:00:00:00"},      {16667, "00:00:00:01"},
        {999999, "00:00:00:59"},   {1500000, "00:00:01:30"},    {3723000000ULL + 983334, "01:02:03:59"},
        {360000000000ULL, "100:00:00:00"},
    };
    bool codes_ok = true;
    for (size_t i = 0; i < sizeof(codes) / sizeof(codes[0]); i++) {
        char got[16];
        viewer_timecode(codes[i].us, got);
        if (strcmp(got, codes[i].want) != 0) {
            fprintf(stderr, "timecode of %llu us: got %s, want %s\n", (unsigned long long)codes[i].us, got, codes[i].want);
            codes_ok = false;
        }
    }
    EXPECT_TRUE("timecodes count sixty frames to the second", codes_ok);
    struct { double v; const char *want; } rates[] = {
        {256.0, "256"}, {13.76, "13.8"}, {2.3263, "2.33"}, {1.0, "1.00"}, {0.63763, ".638"}, {0.001, ".001"},
    };
    bool rates_ok = true;
    for (size_t i = 0; i < sizeof(rates) / sizeof(rates[0]); i++) {
        char got[8];
        viewer_rate_text(rates[i].v, got);
        rates_ok = rates_ok && strcmp(got, rates[i].want) == 0;
    }
    EXPECT_TRUE("a rate is shown in three digits that matter", rates_ok);
}

int main(void) {
    test_literal_filter();
    test_similarity_filter();
    test_exclude_similarity_filter();
    test_match_ring_wraps();
    test_lazy_large_file_stops_after_first_screen();
    test_next_offset_resumes_next_screen();
    test_backward_tail_window_finds_recent_matches_without_full_scan();
    test_backward_sparse_window_reports_partial();
    test_budget_ending_mid_line_stops_on_a_line_boundary();
    test_forward_scan_leaves_fd_at_next_offset();
    test_backward_window_never_cuts_a_line();
    test_similar_and_exclude_together();
    test_transport_rules();
    test_pane_transport_rules();
    test_timecode_and_rate_text();
    if (failures) {
        fprintf(stderr, "viewer_filter_test: %d failure(s)\n", failures);
        return 1;
    }
    puts("PASS: viewer filter engine and transport");
    return 0;
}

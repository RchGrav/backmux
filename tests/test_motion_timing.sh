#!/usr/bin/env bash
# Exercise the production timing functions against a synthetic monotonic clock.
set -euo pipefail
cd "$(dirname "$0")/.."
root="$(mktemp -d)"
trap 'if [[ -f "$root/timing" ]]; then unlink "$root/timing"; fi; rmdir "$root"' EXIT
"${CC:-cc}" -std=c11 -Wall -Wextra -Wpedantic -Werror -Isrc/console -x c - -lm -o "$root/timing" <<'C'
#include "motion.h"
#include <assert.h>
#include <stdio.h>

int g_motion_percent = 100;

static int intermediate_rows(int step) {
    const double duration = motion_travel_ms(0, 30, 30, false);
    int prior = 0, rows = 0;
    for (int now = step; now < duration; now += step) {
        int row = (int)round(30 * motion_ease(now / duration));
        assert(row >= prior && row <= 30);
        if (row > prior && row < 30) rows++;
        prior = row;
    }
    return rows;
}

int main(void) {
    assert(motion_refresh_ms(false, false) == -1);
    assert(motion_refresh_ms(false, true) == -1);
    assert(motion_refresh_ms(true, true) == 0);
    int step = motion_refresh_ms(true, false);
    assert(step == 4);
    assert(motion_scaled_ms() == 75);
    assert(motion_travel_ms(60, 0, 30, true) == 150);
    assert(motion_duration_ms(90) == 90);
    int earlier = intermediate_rows(16), current = intermediate_rows(step);
    assert(current > 2 * earlier);
    g_motion_percent = 20;
    assert(motion_scaled_ms() == 375 && motion_duration_ms(90) == 450);
    g_motion_percent = 500;
    assert(motion_scaled_ms() == 15 && motion_duration_ms(90) == 18);
    assert(intermediate_rows(step) >= 2);
    printf("30-row glide, distinct intermediate rows at 100%%: %d -> %d\n", earlier, current);
    return 0;
}
C
"$root/timing"

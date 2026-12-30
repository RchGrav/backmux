#include <assert.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "bt_cabi.h"

int main(int argc, char **argv) {
    assert(bt_semantics_version() == 1u);
    assert(blood_last_trap_code() == 0);

    uint64_t beat = 999u;
    uint64_t offset_ns = 999u;
    int32_t rc = bt_beat_divmod(86400000000000ULL, &beat, &offset_ns);
    assert(rc == 0 && blood_last_trap_code() == 0);
    assert(beat == 1382400ULL && offset_ns == 0ULL);

    uint64_t rem = 0ULL;
    uint64_t steps = 0ULL;
    rc = bt_phase_advance_240hz(4166666ULL, &rem, &steps);
    assert(rc == 0 && steps == 0ULL && rem == 999999840ULL);
    rc = bt_phase_advance_240hz(1ULL, &rem, &steps);
    assert(rc == 0 && steps == 1ULL && rem == 80ULL);

    uint64_t bnd = 0ULL;
    rc = bt_first_eligible_boundary(37000000ULL, 240ULL, 1ULL, &bnd);
    assert(rc == 0 && bnd == 9ULL);

    const int64_t cols[4] = {0, 4, 8, 12};
    const uint64_t flick_ns[4] = {1000000ULL, 3000000ULL, 5000000ULL, 7000000ULL};
    const uint64_t drag_ns[4] = {1000000ULL, 19000000ULL, 37000000ULL, 55000000ULL};
    int64_t f_num = 0, d_num = 0;
    uint64_t f_den = 0, d_den = 0;
    rc = bt_gesture_velocity_x(cols, 4, flick_ns, 4, &f_num, &f_den);
    assert(rc == 0 && f_num == 2000 && f_den == 1ULL);
    rc = bt_gesture_velocity_x(cols, 4, drag_ns, 4, &d_num, &d_den);
    assert(rc == 0 && d_num == 2000 && d_den == 9ULL);
    assert(f_num * (int64_t)d_den == 9 * d_num * (int64_t)f_den);

    uint64_t sc_bytes = 0ULL;
    uint64_t cp_digest = 0ULL;
    rc = bt_sidecar_checkpoint_selftest(0xB7202026ULL, &sc_bytes, &cp_digest);
    assert(rc == 0 && blood_last_trap_code() == 0);
    assert(sc_bytes > 0ULL && cp_digest != 0ULL);

    uint64_t d4min = 0ULL;
    uint64_t chits = 0ULL;
    rc = bt_seek_reverse_selftest(0xB7302026ULL, &d4min, &chits);
    assert(rc == 0 && blood_last_trap_code() == 0);
    assert(d4min != 0ULL && chits >= 1ULL);

    if (argc >= 2) {
        FILE *fp = fopen(argv[1], "rb");
        assert(fp != NULL);
        assert(fseek(fp, 0, SEEK_END) == 0);
        long len = ftell(fp);
        assert(len > 0);
        assert(fseek(fp, 0, SEEK_SET) == 0);
        uint8_t *buf = (uint8_t *)malloc((size_t)len);
        assert(buf != NULL);
        size_t nread = fread(buf, 1, (size_t)len, fp);
        fclose(fp);
        assert(nread == (size_t)len);

        uint64_t boundaries_ok = 0ULL;
        uint64_t digest = 0ULL;
        rc = bt_verify_timing_vectors_json(buf, nread, &boundaries_ok, &digest);
        free(buf);
        assert(rc == 0 && blood_last_trap_code() == 0);
        assert(boundaries_ok == 9ULL && digest != 0ULL);
        printf("c11_host_test: ok version=1 boundaries=%" PRIu64 " digest=0x%016" PRIx64 "\n",
               boundaries_ok, digest);
    } else {
        printf("c11_host_test: ok version=1 (inline checks)\n");
    }
    return 0;
}

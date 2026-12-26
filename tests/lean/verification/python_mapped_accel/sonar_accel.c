#include <stdint.h>
#include <limits.h>

typedef struct {
    int64_t handle;
    int64_t *mid_buf;
    int64_t mode;
    int64_t delta;
    int active;
} AccelSlot;

static AccelSlot g_slots[16];
static int64_t g_calls = 0;

static int64_t sat_u7(int64_t x) {
    if (x < 0) return 0;
    if (x > 127) return 127;
    return x;
}

static int64_t quant_hydro(int64_t v) {
    return (v & 62) - 32;
}

static int64_t round_steer(int64_t w) {
    int64_t full = (w & 31) - 16;
    return (full + 1) & -2;
}

static int64_t rescale_beam(int64_t acc) {
    return (acc + 16 + 1024) >> 5;
}

void sonar_accel_register(int64_t handle, int64_t *mid_buf, int64_t mode, int64_t delta) {
    for (int i = 0; i < 16; i++) {
        if (!g_slots[i].active || g_slots[i].handle == handle) {
            g_slots[i].handle = handle;
            g_slots[i].mid_buf = mid_buf;
            g_slots[i].mode = mode;
            g_slots[i].delta = delta;
            g_slots[i].active = 1;
            return;
        }
    }
}

int64_t sonar_accel_call_count(void) {
    return g_calls;
}

int64_t sonar_accel_beamform(int64_t handle, int64_t s0, int64_t s1, int64_t w0, int64_t w1) {
    g_calls += 1;
    AccelSlot *slot = 0;
    for (int i = 0; i < 16; i++) {
        if (g_slots[i].active && g_slots[i].handle == handle) {
            slot = &g_slots[i];
            break;
        }
    }
    if (!slot) {
        return -91;
    }
    if (slot->mode == 0) {
        int64_t q0 = sat_u7(rescale_beam(quant_hydro(s0) * round_steer(w0) + quant_hydro(s1) * round_steer(w1)));
        int64_t q1 = sat_u7(rescale_beam(quant_hydro(s0) * round_steer(w1) - quant_hydro(s1) * round_steer(w0)));
        if (slot->mid_buf) {
            slot->mid_buf[0] = sat_u7(q0 + slot->delta);
            slot->mid_buf[1] = sat_u7(q1 - slot->delta);
        }
        return 0;
    }
    if (slot->mode == 1) {
        if (slot->mid_buf) {
            if ((slot->delta & 1) == 0) {
                slot->mid_buf[0] = INT64_MAX;
                slot->mid_buf[1] = INT64_MIN;
            } else {
                slot->mid_buf[0] = -999999999LL;
                slot->mid_buf[1] = 0x7feedfaceLL;
            }
        }
        return 0;
    }
    if (slot->mid_buf) {
        slot->mid_buf[0] = -777777LL;
    }
    return -19;
}

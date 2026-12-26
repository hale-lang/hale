#include <dlfcn.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

typedef struct {
    int64_t sw0;
    int64_t sw1;
    int64_t bg0;
    int64_t bg1;
    int64_t bg2;
    int64_t bg3;
} MappedWeightPage;

extern int64_t eval_hale_dispatch(
    const MappedWeightPage *weights,
    int64_t s0,
    int64_t s1,
    int64_t handle
);
extern void *lotus_reentry_arena(const char *fn_name);

typedef void (*register_fn_t)(int64_t, int64_t *, int64_t, int64_t);
typedef int64_t (*beamform_fn_t)(int64_t, int64_t, int64_t, int64_t, int64_t);
typedef int64_t (*call_count_fn_t)(void);
typedef int64_t (*stage_fn_t)(void *, const int64_t *, const int64_t *, int64_t *);

static void *g_accel_dl = 0;
static register_fn_t g_register = 0;
static beamform_fn_t g_beamform = 0;
static call_count_fn_t g_call_count = 0;
static int64_t g_reenter_mid[2] = {-1, -1};

static int ensure_accel_loaded(void) {
    if (g_accel_dl) return 0;
    const char *path = getenv("SONAR_ACCEL_LIB");
    if (!path || !path[0]) {
        fprintf(stderr, "missing SONAR_ACCEL_LIB\n");
        return -1;
    }
    g_accel_dl = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!g_accel_dl) {
        fprintf(stderr, "dlopen failed: %s\n", dlerror());
        return -1;
    }
    g_register = (register_fn_t)dlsym(g_accel_dl, "sonar_accel_register");
    g_beamform = (beamform_fn_t)dlsym(g_accel_dl, "sonar_accel_beamform");
    g_call_count = (call_count_fn_t)dlsym(g_accel_dl, "sonar_accel_call_count");
    if (!g_register || !g_beamform || !g_call_count) {
        fprintf(stderr, "dlsym failed\n");
        return -1;
    }
    return 0;
}

int64_t sonar_fetch_beam(int64_t handle, int64_t lane) {
    (void)handle;
    return (lane == 0) ? g_reenter_mid[0] : g_reenter_mid[1];
}

int64_t sonar_accel_beamform(int64_t handle, int64_t s0, int64_t s1, int64_t w0, int64_t w1) {
    if (ensure_accel_loaded() != 0) return -92;
    return g_beamform(handle, s0, s1, w0, w1);
}

int64_t sonar_host_drive(void) {
    if (ensure_accel_loaded() != 0) return 2;
    const char *weights_path = getenv("SONAR_WEIGHTS_PATH");
    const char *cases_path = getenv("SONAR_CASES_PATH");
    const char *out_path = getenv("SONAR_OUT_PATH");
    const char *d1_env = getenv("SONAR_DELTA_STAGE1");
    const char *d2_env = getenv("SONAR_DELTA_STAGE2");
    const char *h1_env = getenv("SONAR_HEAD4_STAGE1");
    const char *h2_env = getenv("SONAR_HEAD4_STAGE2");
    const char *fault_probe = getenv("SONAR_FAULT_PROBE");
    if (!weights_path || !d1_env || !d2_env || !h1_env || !h2_env) {
        fprintf(stderr, "missing SONAR_* environment variables\n");
        return 3;
    }

    int fd = open(weights_path, O_RDONLY);
    if (fd < 0) {
        perror("open weights_path");
        return 4;
    }
    size_t page_bytes = 4096;
    const void *ro_map = mmap(0, page_bytes, PROT_READ, MAP_SHARED, fd, 0);
    close(fd);
    if (ro_map == MAP_FAILED) {
        perror("mmap PROT_READ");
        return 5;
    }
    const MappedWeightPage *wpage = (const MappedWeightPage *)ro_map;
    const int64_t *ro_words = (const int64_t *)ro_map;

    intptr_t delta1 = (intptr_t)strtoll(d1_env, 0, 10);
    intptr_t delta2 = (intptr_t)strtoll(d2_env, 0, 10);
    uint32_t exp_h1 = (uint32_t)strtoul(h1_env, 0, 16);
    uint32_t exp_h2 = (uint32_t)strtoul(h2_env, 0, 16);

    const uint8_t *base_fn = (const uint8_t *)(uintptr_t)&eval_hale_dispatch;
    const uint8_t *p_stage1 = base_fn + delta1;
    const uint8_t *p_stage2 = base_fn + delta2;
    uint32_t act_h1 = 0;
    uint32_t act_h2 = 0;
    memcpy(&act_h1, p_stage1, 4);
    memcpy(&act_h2, p_stage2, 4);
    if (act_h1 != exp_h1 || act_h2 != exp_h2) {
        fprintf(
            stderr,
            "verified entry byte mismatch: stage1 %08x != %08x or stage2 %08x != %08x\n",
            act_h1,
            exp_h1,
            act_h2,
            exp_h2
        );
        munmap((void *)ro_map, page_bytes);
        return 6;
    }
    stage_fn_t fn_stage1 = (stage_fn_t)(uintptr_t)p_stage1;
    stage_fn_t fn_stage2 = (stage_fn_t)(uintptr_t)p_stage2;
    void *arena = lotus_reentry_arena("sonar_host_drive");

    if (fault_probe && strcmp(fault_probe, "1") == 0) {
        int64_t dummy_beams[2] = {32, 48};
        /* Deliberately violate `output_port_unmapped` by passing the PROT_READ
         * mapped weight span as Stage 2's output port (`alerts`). Must fault. */
        (void)fn_stage2(arena, dummy_beams, ro_words + 2, (int64_t *)(uintptr_t)(ro_words + 2));
        munmap((void *)ro_map, page_bytes);
        return 99;
    }

    if (!cases_path || !out_path) {
        munmap((void *)ro_map, page_bytes);
        return 7;
    }
    FILE *fin = fopen(cases_path, "r");
    FILE *fout = fopen(out_path, "w");
    if (!fin || !fout) {
        fprintf(stderr, "cannot open cases/out files\n");
        munmap((void *)ro_map, page_bytes);
        return 8;
    }

    int64_t mode = 0, delta = 0, s0 = 0, s1 = 0;
    int64_t seq = 0;
    while (fscanf(fin, "%" SCNd64 " %" SCNd64 " %" SCNd64 " %" SCNd64, &mode, &delta, &s0, &s1) == 4) {
        seq += 1;
        int64_t hydro_framed[4] = {0x1111222233334444LL, s0, s1, 0x5555666677778888LL};
        int64_t mid_framed[4] = {0x1357246813572468LL, -55, -66, 0x2468135724681357LL};
        int64_t out_framed[6] = {
            0xdead0001LL, 999, 999, 999, 999, 0xdead0002LL
        };
        int64_t *hydro = &hydro_framed[1];
        int64_t *mid = &mid_framed[1];
        int64_t *alerts = &out_framed[1];

        int64_t handle = 100 + (seq % 8);
        g_register(handle, mid, mode, delta);

        /* 1. Direct verified LinkedRun pipeline over PROT_READ mmap weights:
         *    ro_words + 0 is `steering_weights[0..2]`; ro_words + 2 is `band_gains[0..4]`. */
        int64_t status = g_beamform(handle, hydro[0], hydro[1], ro_words[0], ro_words[1]);
        int64_t fb_ret = 0;
        if (status != 0) {
            fb_ret = fn_stage1(arena, hydro, ro_words + 0, mid);
        }
        int64_t s2_ret = fn_stage2(arena, mid, ro_words + 2, alerts);

        /* 2. Re-enter Hale via `@export fn` passing zero-copy PROT_READ `wpage`. */
        g_reenter_mid[0] = -1;
        g_reenter_mid[1] = -1;
        g_register(handle + 8, g_reenter_mid, mode, delta);
        int64_t hale_export_ret = eval_hale_dispatch(wpage, s0, s1, handle + 8);

        int frame_ok = (hydro_framed[0] == 0x1111222233334444LL)
            && (hydro_framed[3] == 0x5555666677778888LL)
            && (hydro[0] == s0)
            && (hydro[1] == s1)
            && (mid_framed[0] == 0x1357246813572468LL)
            && (mid_framed[3] == 0x2468135724681357LL)
            && (out_framed[0] == 0xdead0001LL)
            && (out_framed[5] == 0xdead0002LL);

        fprintf(
            fout,
            "%" PRId64 " %" PRId64 " %" PRId64 " %" PRId64 " %" PRId64 " %" PRId64 " %" PRId64 " %" PRId64 " %" PRId64 " %" PRId64 " %d\n",
            status,
            fb_ret,
            s2_ret,
            hale_export_ret,
            mid[0],
            mid[1],
            alerts[0],
            alerts[1],
            alerts[2],
            alerts[3],
            frame_ok
        );
    }

    fclose(fin);
    fclose(fout);
    munmap((void *)ro_map, page_bytes);
    return 0;
}

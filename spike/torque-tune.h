/* Tiny KEY=VALUE reader for spike/torque-tune.conf.
 *
 * Both daemons load the same file. The GUI writes it and sends SIGHUP, so a
 * slider change is picked up on the next tick instead of after a restart: the
 * proxy can retune the game's own torque without recreating the virtual wheel,
 * and the sidecar can retune its own channels while the car is moving.
 *
 * The file is small and flat, so this deliberately does no shell parsing and
 * nothing dynamic: unknown keys are ignored, missing keys keep the previous
 * value. */
#pragma once

#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>

#define TORQUE_TUNE_MAX 96

static char g_tune_key[TORQUE_TUNE_MAX][40];
static double g_tune_val[TORQUE_TUNE_MAX];
static int g_tune_n;

static const char *torque_tune_path(void) {
    const char *path = getenv("TORQUE_TUNE");
    return (path && *path) ? path : "spike/torque-tune.conf";
}

static int torque_tune_load(void) {
    FILE *f = fopen(torque_tune_path(), "r");
    if (!f) return -1;
    g_tune_n = 0;
    char line[256];
    while (fgets(line, sizeof line, f)) {
        char *s = line;
        while (*s == ' ' || *s == '\t') s++;
        if (*s == '#' || *s == '\n' || *s == '\0') continue;
        char *eq = strchr(s, '=');
        if (!eq) continue;
        *eq = '\0';
        char *key_end = eq;
        while (key_end > s && isspace((unsigned char)key_end[-1])) *--key_end = '\0';
        char *val = eq + 1;
        while (*val == ' ' || *val == '\t') val++;
        char *val_end = val + strlen(val);
        while (val_end > val && isspace((unsigned char)val_end[-1])) *--val_end = '\0';
        if (!*s || !*val) continue;
        if (g_tune_n >= TORQUE_TUNE_MAX) break;
        size_t klen = strlen(s);
        if (klen >= sizeof g_tune_key[0]) klen = sizeof g_tune_key[0] - 1;
        memcpy(g_tune_key[g_tune_n], s, klen);
        g_tune_key[g_tune_n][klen] = '\0';
        g_tune_val[g_tune_n] = strtod(val, NULL);
        g_tune_n++;
    }
    fclose(f);
    return g_tune_n;
}

/* Value for name, or def when the key is absent from the file. */
static double torque_tune(const char *name, double def) {
    for (int i = 0; i < g_tune_n; i++)
        if (strcasecmp(g_tune_key[i], name) == 0) return g_tune_val[i];
    return def;
}

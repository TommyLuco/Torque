#pragma once

struct lmu_telem_sample {
    double speed;          /* m/s */
    double ax, ay, az;     /* local acceleration, m/s^2 */
    double steer;
    double shaft;
    int surface;
    double grip;
    double lat;
    double lon;
    double front_lat;
    double front_lon;
    double load;
};

void lmu_telemetry_init(void);
void lmu_telemetry_tick(int phys_fd);
void lmu_telemetry_shutdown(int phys_fd);
int lmu_telemetry_read(struct lmu_telem_sample *out);

/* Speed seen by the last lmu_telemetry_tick, km/h, or -1 when telemetry is
   stale. Cheap: no shared-memory read, just the cached value. */
double lmu_telemetry_speed_kmh(void);

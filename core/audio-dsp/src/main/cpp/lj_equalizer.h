/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
#ifndef LJ_EQUALIZER_H
#define LJ_EQUALIZER_H
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Opaque stream, one audio consumer and one serialized settings producer.
 * Allocate/destroy/reset only while rendering is stopped. No allocation or lock in processing.
 */
typedef struct lj_equalizer lj_equalizer;
lj_equalizer *lj_eq_create(int sample_rate, int channels);
void lj_eq_destroy(lj_equalizer *eq);
/* preamp is in millibels (-3000..0) and applies even while enabled == 0; 0 is unity. A change of
 * preamp alone keeps the filters running: lower over 20 ms, higher evenly in dB over a second; a
 * tone change crossfades to a new filter bank. lj_eq_reset holds a lower level at once and keeps a
 * higher one rising. Serialized producer only. */
void lj_eq_set_settings(lj_equalizer *eq, int enabled, const int32_t levels[10], int bass, int preamp);
/* Any thread, after lj_eq_set_settings: at the next rendered block the newest preamp, when it is
 * lower than the level in use, holds at once without the 20 ms ramp, including the frames the
 * limiter delays (the level is applied after the limiter, as delayed frames leave it). A louder
 * level ramps as usual. For a quieter output that replaces a louder one: the new device never
 * hears the old level. */
void lj_eq_settle_preamp(lj_equalizer *eq);
void lj_eq_reset(lj_equalizer *eq);
/* Rendering stopped or on the render thread. After a seek or restart the first input frames
 * rise from silence over 5 ms, so a waveform resumed mid-cycle does not click. Reset cancels it. */
void lj_eq_fade_in(lj_equalizer *eq);
int lj_eq_latency_frames(const lj_equalizer *eq);
/* Render thread or stopped: the linear pre-amp gain in force now (mid-ramp included). */
double lj_eq_current_level(const lj_equalizer *eq);
/* Render thread or stopped: the linear pre-amp gain when a rise is currently under way, else 0. */
double lj_eq_rising_level(const lj_equalizer *eq);
/* Render thread or stopped: the linear pre-amp gain in force when a louder level was published but no block has
 * rendered since (an edit made while paused), else 0. Carried into a new core, it rises over its second there. */
double lj_eq_pending_raise_level(const lj_equalizer *eq);
/* Render thread or stopped: the loudest linear pre-amp gain applied to any frame rendered since the previous call
 * (the frames of a drain included), or 0 when none was. What the audio handed on really carries, mid-ramp
 * included, where the published level only says where it is heading. lj_eq_reset forgets it. */
double lj_eq_take_peak_level(lj_equalizer *eq);
/* Render thread or stopped: the loudest linear pre-amp gain any of the next `frames` rendered frames can carry
 * with what is published now. Never below what they then carry; equal to it unless a level is published in
 * between. A rise climbs evenly in dB, so this is the level `frames` further into it. */
double lj_eq_level_ahead(const lj_equalizer *eq, int frames);
/* Any thread: the newest published level holds at once at the next rendered block (or reset), up or down, with
 * nothing pending (the output changed while stopped: the new device's level, not a rise from the old one's). */
void lj_eq_snap_preamp(lj_equalizer *eq);
/* Stopped, before lj_eq_reset: the level a new core starts from, so a rise under way in the stream it replaces
 * carries on instead of jumping to the target. Ignored outside (0, 1]. */
void lj_eq_start_level(lj_equalizer *eq, double level);
int lj_eq_channel_count(const lj_equalizer *eq);
/* Float entry points preserve the fixed delay, including bypass. Buffers are in-place. */
void lj_eq_process_f32(lj_equalizer *eq, float *interleaved, int frames);
void lj_eq_process_planar(lj_equalizer *eq, float *const *channels, int frames);
/* Media3 streaming adapters: trim priming silence, drain exactly the pending input frames.
 * A drain pushes the delayed frames out with silence, then puts the filters and the limiter back
 * as the last input frame left them: frames rendered next continue the stream as if it had not
 * ended, and only the limiter's view past the end (the drained frames' gain) was of silence.
 * lj_eq_reset starts an unrelated stream. */
int lj_eq_render_s16(lj_equalizer *eq, const void *input, void *output, int frames);
int lj_eq_render_s16_to_f32(lj_equalizer *eq, const void *input, void *output, int frames);
int lj_eq_pending_frames(const lj_equalizer *eq);
int lj_eq_drain_s16(lj_equalizer *eq, void *output, int capacity_frames);
int lj_eq_drain_f32(lj_equalizer *eq, void *output, int capacity_frames);
/* UI takes the minimum gain since the previous read. A paused/stale stream returns unity. */
float lj_eq_take_meter_gain(lj_equalizer *eq);
/* Control/UI thread only. Returns static headroom; out_db receives the linear tone response. */
float lj_eq_frequency_response(int sample_rate, int enabled, const int32_t levels[10], int bass,
    const float *frequencies, float *out_db, int count);
#ifdef __cplusplus
}
#endif
#endif

/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
#import "lj_equalizer_ios.h"
#import <AudioToolbox/AudioToolbox.h>
#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstring>
#include <mutex>

struct LJRenderState {
    lj_equalizer *core = nullptr;
    AudioBufferList *input = nullptr;
    uint32_t channels = 0, capacity = 0;
    void *storage[32] = {};
    /** A restart's fade outlives AVAudioEngine.stop(), which drops the core it was armed on. */
    std::atomic<bool> fadePending{false};
    /** Applied to the output after the core; 1 leaves the samples untouched (see lj_eq_ios_set_output_gain). */
    std::atomic<float> outputGain{1.f};
};

@interface LJEqualizerAudioUnit : AUAudioUnit {
    AUAudioUnitBus *_inputBus, *_outputBus;
    AUAudioUnitBusArray *_inputs, *_outputs;
    AVAudioPCMBuffer *_inputBuffer;
    LJRenderState _render;
    std::mutex _control;
    std::array<int32_t, 10> _levels;
    int _enabled, _bass, _preamp;
    bool _hasSettings;
    /* The level the last core had reached (or was raised from while stopped) when its resources went: a load or a cue
     * builds a new core, and a rise carries on in it instead of jumping to the target. 0 before any core. */
    double _lastLevel;
}
- (void)setEnabled:(int)enabled levels:(const int32_t *)levels bass:(int)bass preamp:(int)preamp;
- (void)setOutputGain:(float)gain;
- (void)resetDSP;
- (void)settlePreamp;
- (void)snapPreamp;
- (void)restartDSP;
- (int)sampleRate;
- (float)takeMeterGain;
@end

@implementation LJEqualizerAudioUnit
- (instancetype)initWithComponentDescription:(AudioComponentDescription)description options:(AudioComponentInstantiationOptions)options error:(NSError **)error {
    self = [super initWithComponentDescription:description options:options error:error];
    if (self) {
        AVAudioFormat *format = [[AVAudioFormat alloc] initStandardFormatWithSampleRate:44100 channels:2];
        _inputBus = [[AUAudioUnitBus alloc] initWithFormat:format error:error];
        _outputBus = [[AUAudioUnitBus alloc] initWithFormat:format error:error];
        if (!_inputBus || !_outputBus) return nil;
        _inputBus.maximumChannelCount = 32;
        _outputBus.maximumChannelCount = 32;
        _inputs = [[AUAudioUnitBusArray alloc] initWithAudioUnit:self busType:AUAudioUnitBusTypeInput busses:@[_inputBus]];
        _outputs = [[AUAudioUnitBusArray alloc] initWithAudioUnit:self busType:AUAudioUnitBusTypeOutput busses:@[_outputBus]];
        self.maximumFramesToRender = 4096;
    }
    return self;
}
- (AUAudioUnitBusArray *)inputBusses { return _inputs; }
- (AUAudioUnitBusArray *)outputBusses { return _outputs; }
- (NSArray<NSNumber *> *)channelCapabilities { return @[@(-1), @(-1)]; }
- (NSTimeInterval)latency {
    const double rate = _inputBus.format.sampleRate;
    return rate > 0 ? double(std::max(1, int(rate) / 200)) / rate : 0.005;
}
- (BOOL)shouldChangeToFormat:(AVAudioFormat *)format forBus:(AUAudioUnitBus *)bus {
    return !self.renderResourcesAllocated && format.commonFormat == AVAudioPCMFormatFloat32 && !format.interleaved &&
        format.channelCount > 0 && format.channelCount <= 32 && format.sampleRate > 0 && format.sampleRate <= 768000;
}
- (BOOL)allocateRenderResourcesAndReturnError:(NSError **)error {
    if (self.renderResourcesAllocated) return YES;
    if (![super allocateRenderResourcesAndReturnError:error]) return NO;
    const AVAudioFormat *input = _inputBus.format, *output = _outputBus.format;
    if (input.sampleRate != output.sampleRate || input.channelCount != output.channelCount ||
        input.commonFormat != AVAudioPCMFormatFloat32 || output.commonFormat != AVAudioPCMFormatFloat32 ||
        input.interleaved || output.interleaved) {
        [self setRenderResourcesAllocated:NO];
        if (error) *error = [NSError errorWithDomain:NSOSStatusErrorDomain code:kAudioUnitErr_FormatNotSupported userInfo:nil];
        return NO;
    }
    std::lock_guard<std::mutex> guard(_control);
    _inputBuffer = [[AVAudioPCMBuffer alloc] initWithPCMFormat:_inputBus.format frameCapacity:self.maximumFramesToRender];
    _render.core = lj_eq_create(int(input.sampleRate), int(input.channelCount));
    if (!_inputBuffer || !_render.core) {
        lj_eq_destroy(_render.core); _render.core = nullptr; _inputBuffer = nil;
        [self setRenderResourcesAllocated:NO];
        if (error) *error = [NSError errorWithDomain:NSOSStatusErrorDomain code:kAudioUnitErr_FailedInitialization userInfo:nil];
        return NO;
    }
    _render.input = _inputBuffer.mutableAudioBufferList;
    _render.channels = input.channelCount; _render.capacity = self.maximumFramesToRender;
    for (uint32_t c = 0; c < _render.channels; ++c) _render.storage[c] = _render.input->mBuffers[c].mData;
    lj_eq_set_settings(_render.core, _enabled, _levels.data(), _bass, _preamp);
    if (_lastLevel > 0) {
        lj_eq_start_level(_render.core, _lastLevel);
        _lastLevel = 0;
    }
    lj_eq_reset(_render.core);
    if (_render.fadePending.load()) lj_eq_fade_in(_render.core);
    return YES;
}
- (void)deallocateRenderResources {
    std::lock_guard<std::mutex> guard(_control);
    // A rise under way, or a louder level published while stopped (an edit made while paused): the next core rises on.
    if (_render.core) {
        const double rising = lj_eq_rising_level(_render.core);
        _lastLevel = rising > 0 ? rising : lj_eq_pending_raise_level(_render.core);
    }
    lj_eq_destroy(_render.core); _render.core = nullptr; _render.input = nullptr;
    _inputBuffer = nil;
    [super deallocateRenderResources];
}
- (void)dealloc { lj_eq_destroy(_render.core); }
- (AUInternalRenderBlock)internalRenderBlock {
    LJRenderState *state = &_render;
    return ^AUAudioUnitStatus(AudioUnitRenderActionFlags *flags, const AudioTimeStamp *timestamp,
        AUAudioFrameCount count, NSInteger bus, AudioBufferList *output,
        const AURenderEvent *events, AURenderPullInputBlock pull) {
        if (!state->core || !pull) return kAudioUnitErr_Uninitialized;
        if (count > state->capacity || output->mNumberBuffers != state->channels) return kAudioUnitErr_TooManyFramesToProcess;
        for (uint32_t c = 0; c < state->channels; ++c) {
            state->input->mBuffers[c].mData = state->storage[c];
            state->input->mBuffers[c].mDataByteSize = count * sizeof(float);
        }
        const AUAudioUnitStatus status = pull(flags, timestamp, count, 0, state->input);
        if (status != noErr) return status;
        // Silence pulled before the player node starts must not use up the fade; the first real audio does.
        if (state->fadePending.load(std::memory_order_relaxed)) {
            if (*flags & kAudioUnitRenderAction_OutputIsSilence) lj_eq_fade_in(state->core);
            else state->fadePending.store(false, std::memory_order_relaxed);
        }
        if (*flags & kAudioUnitRenderAction_OutputIsSilence) {
            for (uint32_t c = 0; c < state->channels; ++c) std::memset(state->input->mBuffers[c].mData, 0, count * sizeof(float));
        }
        float *channels[32];
        for (uint32_t c = 0; c < state->channels; ++c) {
            AudioBuffer &target = output->mBuffers[c];
            if (!target.mData) target.mData = state->input->mBuffers[c].mData;
            else if (target.mData != state->input->mBuffers[c].mData) std::memcpy(target.mData, state->input->mBuffers[c].mData, count * sizeof(float));
            target.mDataByteSize = count * sizeof(float); target.mNumberChannels = 1;
            channels[c] = static_cast<float *>(target.mData);
        }
        lj_eq_process_planar(state->core, channels, int(count));
        // Exactly 1 for every layout but mono: then no sample is touched, and the output is what it was bit for bit.
        const float outputGain = state->outputGain.load(std::memory_order_relaxed);
        if (outputGain != 1.f) {
            for (uint32_t c = 0; c < state->channels; ++c) for (AUAudioFrameCount i = 0; i < count; ++i) channels[c][i] *= outputGain;
        }
        *flags &= ~kAudioUnitRenderAction_OutputIsSilence;
        return noErr;
    };
}
- (void)setEnabled:(int)enabled levels:(const int32_t *)levels bass:(int)bass preamp:(int)preamp {
    std::lock_guard<std::mutex> guard(_control);
    if (!_render.core && _hasSettings && preamp > _preamp && _lastLevel <= 0) {
        const int clamped = std::clamp(_preamp, -3000, 0);
        _lastLevel = clamped == 0 ? 1.0 : std::pow(10.0, clamped / 2000.0);
    }
    if (_hasSettings && preamp < _preamp && _lastLevel > 0) {
        const int clampedNew = std::clamp(preamp, -3000, 0);
        const double newGain = clampedNew == 0 ? 1.0 : std::pow(10.0, clampedNew / 2000.0);
        if (newGain <= _lastLevel * 1.0000001) _lastLevel = 0;
    }
    _enabled = enabled; _bass = bass; _preamp = preamp; _hasSettings = true;
    std::memcpy(_levels.data(), levels, sizeof(int32_t) * 10);
    if (_render.core) lj_eq_set_settings(_render.core, _enabled, _levels.data(), _bass, _preamp);
}
- (void)setOutputGain:(float)gain { _render.outputGain.store(gain, std::memory_order_relaxed); }
- (void)resetDSP { std::lock_guard<std::mutex> guard(_control); _render.fadePending.store(false); if (_render.core) lj_eq_reset(_render.core); }
- (void)settlePreamp { std::lock_guard<std::mutex> guard(_control); if (_render.core) lj_eq_settle_preamp(_render.core); }
- (void)snapPreamp {
    std::lock_guard<std::mutex> guard(_control);
    _lastLevel = 0;
    if (_render.core) lj_eq_snap_preamp(_render.core);
}
// The engine is stopped here, and stop() may have released the render resources: the fade then
// waits for the next allocation instead of vanishing with the old core.
- (void)restartDSP {
    std::lock_guard<std::mutex> guard(_control);
    _render.fadePending.store(true);
    if (_render.core) { lj_eq_reset(_render.core); lj_eq_fade_in(_render.core); }
}
- (int)sampleRate { std::lock_guard<std::mutex> guard(_control); return _render.core ? int(_inputBus.format.sampleRate) : 0; }
- (float)takeMeterGain { std::lock_guard<std::mutex> guard(_control); return lj_eq_take_meter_gain(_render.core); }
@end

AVAudioUnit *lj_eq_ios_create(void) {
    static AudioComponentDescription description = {kAudioUnitType_Effect, 'LJeq', 'LtJm', 0, 0};
    static dispatch_once_t once;
    dispatch_once(&once, ^{ [AUAudioUnit registerSubclass:LJEqualizerAudioUnit.class asComponentDescription:description name:@"LatentJam: Equalizer" version:1]; });
    return [[AVAudioUnitEffect alloc] initWithAudioComponentDescription:description];
}
void lj_eq_ios_set_settings(AVAudioUnit *unit, int enabled, const int32_t *levels, int bass, int preamp) {
    [(LJEqualizerAudioUnit *)unit.AUAudioUnit setEnabled:enabled levels:levels bass:bass preamp:preamp];
}
void lj_eq_ios_set_output_gain(AVAudioUnit *unit, float gain) {
    // Anything but a sane positive gain is no gain: a wrong value here would be heard on every sample.
    const bool sane = std::isfinite(gain) && gain > 0.f && gain <= 4.f;
    [(LJEqualizerAudioUnit *)unit.AUAudioUnit setOutputGain:sane ? gain : 1.f];
}
void lj_eq_ios_reset(AVAudioUnit *unit) { [(LJEqualizerAudioUnit *)unit.AUAudioUnit resetDSP]; }
void lj_eq_ios_settle_preamp(AVAudioUnit *unit) { [(LJEqualizerAudioUnit *)unit.AUAudioUnit settlePreamp]; }
void lj_eq_ios_snap_preamp(AVAudioUnit *unit) { [(LJEqualizerAudioUnit *)unit.AUAudioUnit snapPreamp]; }
void lj_eq_ios_restart(AVAudioUnit *unit) { [(LJEqualizerAudioUnit *)unit.AUAudioUnit restartDSP]; }
int lj_eq_ios_sample_rate(AVAudioUnit *unit) { return [(LJEqualizerAudioUnit *)unit.AUAudioUnit sampleRate]; }
float lj_eq_ios_take_meter_gain(AVAudioUnit *unit) { return [(LJEqualizerAudioUnit *)unit.AUAudioUnit takeMeterGain]; }

int lj_eq_ios_connect(AVAudioEngine *engine, AVAudioNode *source, AVAudioUnit *unit, AVAudioFormat *format) {
    if (engine.running) return 0;
    @try {
        [engine disconnectNodeOutput:source];
        [engine detachNode:unit];
        AUAudioUnit *au = unit.AUAudioUnit;
        [au deallocateRenderResources];
        NSError *error = nil;
        BOOL configured = [au.inputBusses[0] setFormat:format error:&error] &&
            [au.outputBusses[0] setFormat:format error:&error];
        if (!configured) return 0;
        [engine attachNode:unit];
        [engine connect:source to:unit format:format];
        [engine connect:unit to:engine.mainMixerNode format:format];
        return 1;
    } @catch (NSException *exception) {
        return 0;
    }
}

int lj_eq_ios_file_decodes(AVAudioFile *file) {
    @try {
        AVAudioFrameCount frames = (AVAudioFrameCount)MIN(file.length, (AVAudioFramePosition)1024);
        if (frames == 0) return 0;
        AVAudioPCMBuffer *probe = [[AVAudioPCMBuffer alloc] initWithPCMFormat:file.processingFormat frameCapacity:frames];
        if (probe == nil) return 0;
        file.framePosition = 0;
        BOOL read = [file readIntoBuffer:probe frameCount:frames error:nil] && probe.frameLength > 0;
        file.framePosition = 0;
        return read ? 1 : 0;
    } @catch (NSException *exception) {
        return 0;
    }
}

int lj_eq_ios_read_at(AVAudioFile *file, AVAudioPCMBuffer *buffer, int64_t start, uint32_t frames) {
    @try {
        file.framePosition = start;
        return [file readIntoBuffer:buffer frameCount:frames error:nil] && buffer.frameLength > 0 ? 1 : 0;
    } @catch (NSException *exception) {
        return 0;
    }
}

int lj_eq_ios_read_next(AVAudioFile *file, AVAudioPCMBuffer *buffer) {
    @try {
        return [file readIntoBuffer:buffer error:nil] ? 1 : 0;
    } @catch (NSException *exception) {
        return -1;
    }
}

int lj_eq_ios_connect_deck(AVAudioEngine *engine, AVAudioPlayerNode *player, AVAudioMixerNode *mixer, int bus, AVAudioFormat *format) {
    if (bus < 0) return 0;
    @try {
        [engine disconnectNodeOutput:player];
        [engine connect:player to:mixer fromBus:0 toBus:(AVAudioNodeBus)bus format:format];
        return 1;
    } @catch (NSException *exception) {
        return 0;
    }
}

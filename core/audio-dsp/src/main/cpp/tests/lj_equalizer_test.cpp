/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
#include "lj_equalizer.h"
#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <new>
#include <thread>
#include <vector>

static std::atomic<bool> watch{false};
static std::atomic<int> allocations{0};
void *operator new(std::size_t size) { if (watch.load()) ++allocations; if (void *p = std::malloc(size)) return p; throw std::bad_alloc(); }
void operator delete(void *p) noexcept { std::free(p); }
void operator delete(void *p, std::size_t) noexcept { std::free(p); }
static void require(bool value, const char *message) { if (!value) { std::fprintf(stderr,"FAIL: %s\n",message); std::abort(); } }

int main() {
    int32_t levels[10] = {};
    for (int rate : {8000,16000,44100,48000,96000,192000}) for (int channels : {1,2,6}) {
        auto *eq = lj_eq_create(rate,channels); require(eq,"create");
        lj_eq_set_settings(eq,0,levels,0); lj_eq_reset(eq);
        const int latency=lj_eq_latency_frames(eq), frames=latency+1000;
        std::vector<float> input(frames*channels), output;
        for (int i=0;i<1000*channels;++i) input[i]=float((i%137)-68)/128;
        output=input; lj_eq_process_f32(eq,output.data(),frames);
        for (int i=0;i<1000*channels;++i) require(output[latency*channels+i]==input[i],"float bypass must be bit-exact");
        lj_eq_reset(eq);
        std::vector<int16_t> pcm(4000*channels), decoded(pcm.size());
        for (size_t i=0;i<pcm.size();++i) pcm[i]=int16_t(i%65536-32768);
        int written=0;
        for (int offset=0;offset<4000;offset+=137) {
            int count=std::min(137,4000-offset);
            written+=lj_eq_render_s16(eq,pcm.data()+offset*channels,decoded.data()+written*channels,count);
        }
        written+=lj_eq_drain_s16(eq,decoded.data()+written*channels,4000-written);
        require(written==4000 && pcm==decoded,"PCM16 chunking/EOS must preserve frames and bits");
        lj_eq_destroy(eq);
    }
    for (int rate : {8000,44100,48000,192000}) {
        auto *eq=lj_eq_create(rate,2); lj_eq_set_settings(eq,0,levels,0); lj_eq_reset(eq);
        const int latency=lj_eq_latency_frames(eq), fade=std::max(1,rate/200), frames=latency+fade+500;
        std::vector<float> constant(frames*2,0.5f); lj_eq_fade_in(eq); lj_eq_process_f32(eq,constant.data(),frames);
        require(constant[latency*2]<0.01f,"fade-in starts from near silence");
        for (int i=1;i<fade;++i) require(constant[(latency+i)*2]>=constant[(latency+i-1)*2] && constant[(latency+i)*2+1]==constant[(latency+i)*2],"fade-in rises monotonically on linked channels");
        for (int i=fade;i<fade+500;++i) require(constant[(latency+i)*2]==0.5f,"after the fade bypass is bit-exact again");
        lj_eq_fade_in(eq); lj_eq_reset(eq);
        std::vector<float> after(frames*2,0.5f); lj_eq_process_f32(eq,after.data(),frames);
        require(after[latency*2]==0.5f,"reset cancels an armed fade");
        lj_eq_destroy(eq);
    }
    auto *eq=lj_eq_create(48000,2);
    for (auto &level:levels) level=1200;
    lj_eq_set_settings(eq,1,levels,1000); lj_eq_reset(eq);
    std::vector<float> signal(48000*2);
    for (int i=0;i<48000;++i) { signal[2*i]=float(3*std::sin(2*3.141592653589793*40*i/48000)); signal[2*i+1]=-signal[2*i]/4; }
    watch=true;
    for (int i=0;i<48000;i+=512) lj_eq_process_f32(eq,signal.data()+2*i,std::min(512,48000-i));
    lj_eq_set_settings(eq,1,levels,0);
    watch=false;
    require(allocations.load()==0,"processing and publication must not allocate");
    for (int i=0;i<48000;++i) {
        require(std::isfinite(signal[2*i]) && std::abs(signal[2*i])<=0.944062f,"sample ceiling");
        require(std::abs(signal[2*i+1]+signal[2*i]/4)<0.000001f,"stereo linking");
    }
    for (int channels : {1,2,6}) {
        // Media3 ends a stream at every automatic track change and renders the next into the same core.
        auto *whole=lj_eq_create(48000,channels), *split=lj_eq_create(48000,channels);
        for (auto *core : {whole,split}) { lj_eq_set_settings(core,1,levels,1000); lj_eq_reset(core); }
        const int frames=9000, cut=4321, latency=lj_eq_latency_frames(split);
        std::vector<int16_t> pcm(frames*channels), one(pcm.size()), two(pcm.size());
        for (int i=0;i<frames;++i) for (int c=0;c<channels;++c) pcm[i*channels+c]=int16_t(12000*std::sin(2*3.141592653589793*(60+40*c)*i/48000));
        int written=lj_eq_render_s16(whole,pcm.data(),one.data(),frames);
        written+=lj_eq_drain_s16(whole,one.data()+written*channels,frames-written);
        require(written==frames,"one stream returns its frames");
        watch=true;
        written=lj_eq_render_s16(split,pcm.data(),two.data(),cut);
        written+=lj_eq_drain_s16(split,two.data()+written*channels,7);
        written+=lj_eq_drain_s16(split,two.data()+written*channels,frames-written);
        require(written==cut && lj_eq_pending_frames(split)==0,"an ended stream returns exactly its frames, also drained in pieces");
        written+=lj_eq_render_s16(split,pcm.data()+cut*channels,two.data()+written*channels,frames-cut);
        written+=lj_eq_drain_s16(split,two.data()+written*channels,frames-written);
        watch=false;
        require(written==frames && allocations.load()==0,"ending and continuing a stream must not allocate");
        // The drained frames were limited without the next stream in view; every other frame is the one stream's.
        require(std::equal(one.begin(),one.begin()+(cut-latency)*channels,two.begin()),"a stream is unchanged up to its drained frames");
        require(std::equal(one.begin()+cut*channels,one.end(),two.begin()+cut*channels),"the next render continues a drained stream bit-exactly");
        lj_eq_destroy(whole); lj_eq_destroy(split);
    }
    lj_eq_reset(eq);
    std::atomic<bool> start{false};
    std::thread producer([&] {
        while (!start.load()) {}
        for (int i=0;i<20000;++i) {
            int32_t curve[10]; for (int j=0;j<10;++j) curve[j]=(i+j)%2?1200:-1200;
            lj_eq_set_settings(eq,i%3!=0,curve,i%1001);
        }
        int32_t flat[10]={}; lj_eq_set_settings(eq,0,flat,0);
    });
    float block[256*2]={}; start=true;
    for (int i=0;i<20000;++i) {
        for (int j=0;j<512;++j) block[j]=j%2?0.2f:-0.2f;
        lj_eq_process_f32(eq,block,256);
        for (float sample:block) require(std::isfinite(sample) && std::abs(sample)<=1,"live concurrent publication");
    }
    producer.join();
    for (int i=0;i<400;++i) { for (float &sample:block) sample=0.1f; lj_eq_process_f32(eq,block,256); }
    for (float sample:block) require(sample==0.1f,"latest bypass command must not be lost");
    lj_eq_destroy(eq);
    std::printf("PASS: bypass, restart fade, layouts/rates, EOS, stream continuation, stereo ceiling, zero allocations, concurrent settings\n");
}

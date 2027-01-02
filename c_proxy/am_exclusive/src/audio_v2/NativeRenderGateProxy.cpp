#include "NativeRenderGateProxy.h"

#include <algorithm>
#include <avrt.h>
#include <ksmedia.h>
#include <new>

namespace ammod::audio_v2 {

namespace {

constexpr REFERENCE_TIME kReferenceTimePerSecond = 10000000;

// Apple never needs to observe the physical endpoint's Windows shared-mode
// contract.  AME presents one stable software terminal to Apple's scheduler;
// the real device is opened separately by ACv2 in source-native exclusive mode.
constexpr UINT32 kDefaultSoftwareSampleRate = 384000u;
constexpr WORD kDefaultSoftwareChannels = 2u;
constexpr WORD kDefaultSoftwareBitsPerSample = 32u;
constexpr WORD kDefaultSoftwareBlockAlign = 8u;
constexpr REFERENCE_TIME kSoftwareEnginePeriod = 100000; // 10 ms
constexpr REFERENCE_TIME kSoftwareBufferDuration = 220000; // 22 ms

UINT32 FramesForDuration(UINT32 sampleRate, REFERENCE_TIME duration) noexcept {
    if (sampleRate == 0 || duration <= 0) return 0;
    const auto frames =
        (static_cast<std::uint64_t>(sampleRate) * static_cast<std::uint64_t>(duration) +
         static_cast<std::uint64_t>(kReferenceTimePerSecond) - 1u) /
        static_cast<std::uint64_t>(kReferenceTimePerSecond);
    return static_cast<UINT32>(std::max<std::uint64_t>(1u, frames));
}

UINT32 SoftwareQuantumFrames(UINT32 sampleRate) noexcept {
    return FramesForDuration(sampleRate, kSoftwareEnginePeriod);
}

UINT32 SoftwareBufferFrames(UINT32 sampleRate) noexcept {
    return FramesForDuration(sampleRate, kSoftwareBufferDuration);
}

WAVEFORMATEXTENSIBLE DefaultSoftwareMixFormat(UINT32 sampleRate = kDefaultSoftwareSampleRate) noexcept {
    WAVEFORMATEXTENSIBLE format{};
    format.Format.wFormatTag = WAVE_FORMAT_EXTENSIBLE;
    format.Format.nChannels = kDefaultSoftwareChannels;
    format.Format.nSamplesPerSec = sampleRate;
    format.Format.wBitsPerSample = kDefaultSoftwareBitsPerSample;
    format.Format.nBlockAlign = kDefaultSoftwareBlockAlign;
    format.Format.nAvgBytesPerSec = sampleRate * kDefaultSoftwareBlockAlign;
    format.Format.cbSize = sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX);
    format.Samples.wValidBitsPerSample = kDefaultSoftwareBitsPerSample;
    format.dwChannelMask = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT;
    format.SubFormat = KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
    return format;
}

HRESULT AllocateSoftwareMixFormat(WAVEFORMATEX** format,
                                  UINT32 sampleRate = kDefaultSoftwareSampleRate) noexcept {
    if (!format) return E_POINTER;
    *format = nullptr;
    auto* allocated = static_cast<WAVEFORMATEXTENSIBLE*>(
        CoTaskMemAlloc(sizeof(WAVEFORMATEXTENSIBLE)));
    if (!allocated) return E_OUTOFMEMORY;
    *allocated = DefaultSoftwareMixFormat(sampleRate);
    *format = &allocated->Format;
    return S_OK;
}

bool IsUsableSharedFormat(const WAVEFORMATEX* format) noexcept {
    return format && format->nSamplesPerSec != 0 && format->nChannels != 0 &&
        format->nBlockAlign != 0;
}

class PumpSessionControl final : public IAudioSessionControl2 {
public:
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** object) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!object) return E_POINTER;
        *object = nullptr;
        if (iid == __uuidof(IUnknown) || iid == __uuidof(IAudioSessionControl2)) {
            *object = static_cast<IAudioSessionControl2*>(this);
            AddRef();
            return S_OK;
        }
        if (iid == __uuidof(IAudioSessionControl)) {
            *object = static_cast<IAudioSessionControl*>(this);
            AddRef();
            return S_OK;
        }
        return E_NOINTERFACE;
    }

    ULONG STDMETHODCALLTYPE AddRef() override { return ++references_; }

    ULONG STDMETHODCALLTYPE Release() override {
        if (ammod::ProcessExiting()) return 1;
        const ULONG remaining = --references_;
        if (!remaining) delete this;
        return remaining;
    }

    HRESULT STDMETHODCALLTYPE GetState(AudioSessionState* state) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!state) return E_POINTER;
        *state = AudioSessionStateActive;
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE GetDisplayName(LPWSTR* name) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        return CopyString(name, L"Apple Music");
    }

    HRESULT STDMETHODCALLTYPE SetDisplayName(LPCWSTR, LPCGUID) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING; return S_OK; }

    HRESULT STDMETHODCALLTYPE GetIconPath(LPWSTR* path) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        return CopyString(path, L"");
    }

    HRESULT STDMETHODCALLTYPE SetIconPath(LPCWSTR, LPCGUID) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING; return S_OK; }

    HRESULT STDMETHODCALLTYPE GetGroupingParam(GUID* grouping) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!grouping) return E_POINTER;
        *grouping = GUID_NULL;
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE SetGroupingParam(LPCGUID, LPCGUID) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING; return S_OK; }

    HRESULT STDMETHODCALLTYPE RegisterAudioSessionNotification(
        IAudioSessionEvents*) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING; return S_OK; }

    HRESULT STDMETHODCALLTYPE UnregisterAudioSessionNotification(
        IAudioSessionEvents*) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING; return S_OK; }

    HRESULT STDMETHODCALLTYPE GetSessionIdentifier(LPWSTR* identifier) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        return CopyString(identifier, L"AMExclusive/pump-session");
    }

    HRESULT STDMETHODCALLTYPE GetSessionInstanceIdentifier(LPWSTR* identifier) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        return CopyString(identifier, L"AMExclusive/pump-session-instance");
    }

    HRESULT STDMETHODCALLTYPE GetProcessId(DWORD* processId) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!processId) return E_POINTER;
        *processId = GetCurrentProcessId();
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE IsSystemSoundsSession() override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING; return S_FALSE; }

    HRESULT STDMETHODCALLTYPE SetDuckingPreference(BOOL) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING; return S_OK; }

private:
    static HRESULT CopyString(LPWSTR* destination, LPCWSTR value) noexcept {
        if (!destination) return E_POINTER;
        *destination = nullptr;
        const auto length = value ? wcslen(value) : 0u;
        auto* copy = static_cast<LPWSTR>(CoTaskMemAlloc((length + 1u) * sizeof(wchar_t)));
        if (!copy) return E_OUTOFMEMORY;
        if (length) std::memcpy(copy, value, length * sizeof(wchar_t));
        copy[length] = L'\0';
        *destination = copy;
        return S_OK;
    }

    ~PumpSessionControl() = default;

    std::atomic<ULONG> references_{1};
};

} // namespace

// Detachable IAudioClock wrapper: forwards to the real WASAPI shared clock
// while attached, detaches its COM reference during exclusive handoff so the
// endpoint never stays pinned (AUDCLNT_E_DEVICE_IN_USE), and preserves a
// monotonic clock timeline across shared <-> pump <-> shared transitions.
class SwitchableAudioClockProxy final : public IAudioClock {
public:
    SwitchableAudioClockProxy(IAudioClock* inner,
                              std::shared_ptr<SoftwareRenderBuffer> buffer) noexcept
        : inner_(inner), buffer_(std::move(buffer)) {
        QueryPerformanceFrequency(&qpcFreq_);
        if (inner_) {
            UINT64 freq = 0;
            if (SUCCEEDED(inner_->GetFrequency(&freq)) && freq > 0) {
                clockFreq_ = freq;
            }
        }
    }

    void SetSoftwareBuffer(std::shared_ptr<SoftwareRenderBuffer> buffer) noexcept {
        std::lock_guard lock(mutex_);
        buffer_ = std::move(buffer);
    }

    void DetachInner() noexcept {
        IAudioClock* old{};
        {
            std::lock_guard lock(mutex_);
            old = inner_;
            inner_ = nullptr;
            detachBaseTicks_ = lastReturnedTicks_;
            detachSoftPos_ = buffer_ ? buffer_->Position() : 0;
        }
        if (old) old->Release();
    }

    void ReattachInner(IAudioClock* newInner) noexcept {
        IAudioClock* old{};
        {
            std::lock_guard lock(mutex_);
            old = inner_;
            inner_ = newInner;
            if (inner_) {
                inner_->AddRef();
                UINT64 freq = 0;
                if (SUCCEEDED(inner_->GetFrequency(&freq)) && freq > 0) {
                    if (clockFreq_ == 0) clockFreq_ = freq;
                }
            }
            attachOffsetTicks_ = lastReturnedTicks_;
        }
        if (old) old->Release();
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** object) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!object) return E_POINTER;
        *object = nullptr;
        if (iid == __uuidof(IUnknown) || iid == __uuidof(IAudioClock)) {
            *object = static_cast<IAudioClock*>(this);
            AddRef();
            return S_OK;
        }
        return E_NOINTERFACE;
    }

    ULONG STDMETHODCALLTYPE AddRef() override { return ++references_; }

    ULONG STDMETHODCALLTYPE Release() override {
        if (ammod::ProcessExiting()) return 1;
        const ULONG remaining = --references_;
        if (!remaining) delete this;
        return remaining;
    }

    HRESULT STDMETHODCALLTYPE GetFrequency(UINT64* frequency) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!frequency) return E_POINTER;
        std::lock_guard lock(mutex_);
        if (inner_) {
            UINT64 freq = 0;
            const HRESULT hr = inner_->GetFrequency(&freq);
            if (SUCCEEDED(hr) && freq > 0) {
                if (clockFreq_ == 0) clockFreq_ = freq;
                *frequency = clockFreq_;
                return S_OK;
            }
            return hr;
        }
        if (clockFreq_ != 0) {
            *frequency = clockFreq_;
            return S_OK;
        }
        *frequency = buffer_ ? buffer_->Rate() : 0;
        return *frequency != 0 ? S_OK : AUDCLNT_E_NOT_INITIALIZED;
    }

    HRESULT STDMETHODCALLTYPE GetPosition(UINT64* position, UINT64* qpcPosition) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!position) return E_POINTER;
        std::lock_guard lock(mutex_);
        if (inner_) {
            UINT64 rawPos = 0;
            const HRESULT hr = inner_->GetPosition(&rawPos, qpcPosition);
            if (SUCCEEDED(hr)) {
                const UINT64 combined = attachOffsetTicks_ + rawPos;
                if (combined > lastReturnedTicks_) lastReturnedTicks_ = combined;
                *position = lastReturnedTicks_;
            }
            return hr;
        }
        const UINT64 softNow = buffer_ ? buffer_->Position() : detachSoftPos_;
        const UINT64 deltaFrames = softNow >= detachSoftPos_ ? (softNow - detachSoftPos_) : 0;
        const UINT64 rate = buffer_ ? buffer_->Rate() : 0;
        UINT64 deltaTicks = deltaFrames;
        if (clockFreq_ != 0 && rate != 0 && clockFreq_ != rate) {
            deltaTicks = (deltaFrames / rate) * clockFreq_ +
                ((deltaFrames % rate) * clockFreq_) / rate;
        }
        const UINT64 combined = detachBaseTicks_ + deltaTicks;
        if (combined > lastReturnedTicks_) lastReturnedTicks_ = combined;
        *position = lastReturnedTicks_;
        if (!qpcPosition) return S_OK;
        LARGE_INTEGER now{};
        if (!QueryPerformanceCounter(&now) || qpcFreq_.QuadPart <= 0) {
            *qpcPosition = 0;
            return E_FAIL;
        }
        const auto ticks = static_cast<UINT64>(now.QuadPart);
        const auto freq = static_cast<UINT64>(qpcFreq_.QuadPart);
        *qpcPosition = (ticks / freq) * 10000000ULL + ((ticks % freq) * 10000000ULL) / freq;
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE GetCharacteristics(DWORD* characteristics) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!characteristics) return E_POINTER;
        std::lock_guard lock(mutex_);
        if (inner_) return inner_->GetCharacteristics(characteristics);
        *characteristics = 0;
        return S_OK;
    }

private:
    ~SwitchableAudioClockProxy() {
        if (inner_) inner_->Release();
    }

    std::mutex mutex_;
    IAudioClock* inner_{};
    std::shared_ptr<SoftwareRenderBuffer> buffer_;
    LARGE_INTEGER qpcFreq_{};
    UINT64 clockFreq_{};
    UINT64 lastReturnedTicks_{};
    UINT64 detachBaseTicks_{};
    UINT64 detachSoftPos_{};
    UINT64 attachOffsetTicks_{};
    std::atomic<ULONG> references_{1};
};

class SwitchableStreamVolumeProxy final : public IAudioStreamVolume {
public:
    explicit SwitchableStreamVolumeProxy(IAudioStreamVolume* inner, UINT32 channels = 2) noexcept
        : inner_(inner), volumes_(std::max<UINT32>(1u, channels), 1.0f) {
        if (inner_) {
            UINT32 count = 0;
            if (SUCCEEDED(inner_->GetChannelCount(&count)) && count > 0 && count <= 32) {
                volumes_.assign(count, 1.0f);
                (void)inner_->GetAllVolumes(count, volumes_.data());
            }
        }
    }

    void DetachInner() noexcept {
        IAudioStreamVolume* old{};
        {
            std::lock_guard lock(mutex_);
            old = inner_;
            inner_ = nullptr;
        }
        if (old) old->Release();
    }

    void ReattachInner(IAudioStreamVolume* newInner) noexcept {
        IAudioStreamVolume* old{};
        {
            std::lock_guard lock(mutex_);
            old = inner_;
            inner_ = newInner;
            if (inner_) {
                inner_->AddRef();
                UINT32 count = 0;
                if (SUCCEEDED(inner_->GetChannelCount(&count)) && count == volumes_.size()) {
                    (void)inner_->SetAllVolumes(count, volumes_.data());
                }
            }
        }
        if (old) old->Release();
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** object) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!object) return E_POINTER;
        *object = nullptr;
        if (iid == __uuidof(IUnknown) || iid == __uuidof(IAudioStreamVolume)) {
            *object = static_cast<IAudioStreamVolume*>(this);
            AddRef();
            return S_OK;
        }
        return E_NOINTERFACE;
    }

    ULONG STDMETHODCALLTYPE AddRef() override { return ++references_; }

    ULONG STDMETHODCALLTYPE Release() override {
        if (ammod::ProcessExiting()) return 1;
        const ULONG remaining = --references_;
        if (!remaining) delete this;
        return remaining;
    }

    HRESULT STDMETHODCALLTYPE GetChannelCount(UINT32* channelCount) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!channelCount) return E_POINTER;
        std::lock_guard lock(mutex_);
        if (inner_) return inner_->GetChannelCount(channelCount);
        *channelCount = static_cast<UINT32>(volumes_.size());
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE SetChannelVolume(UINT32 channel, const float volume) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (volume < 0.0f || volume > 1.0f) return E_INVALIDARG;
        std::lock_guard lock(mutex_);
        if (channel >= volumes_.size()) return E_INVALIDARG;
        volumes_[channel] = volume;
        return inner_ ? inner_->SetChannelVolume(channel, volume) : S_OK;
    }

    HRESULT STDMETHODCALLTYPE GetChannelVolume(UINT32 channel, float* volume) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!volume) return E_POINTER;
        std::lock_guard lock(mutex_);
        if (channel >= volumes_.size()) return E_INVALIDARG;
        if (inner_) return inner_->GetChannelVolume(channel, volume);
        *volume = volumes_[channel];
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE SetAllVolumes(UINT32 channelCount,
                                             const float* volumes) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!volumes) return E_POINTER;
        std::lock_guard lock(mutex_);
        if (channelCount != volumes_.size()) return E_INVALIDARG;
        for (UINT32 index = 0; index < channelCount; ++index) {
            if (volumes[index] < 0.0f || volumes[index] > 1.0f) return E_INVALIDARG;
        }
        std::copy_n(volumes, volumes_.size(), volumes_.begin());
        return inner_ ? inner_->SetAllVolumes(channelCount, volumes) : S_OK;
    }

    HRESULT STDMETHODCALLTYPE GetAllVolumes(UINT32 channelCount, float* volumes) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!volumes) return E_POINTER;
        std::lock_guard lock(mutex_);
        if (channelCount != volumes_.size()) return E_INVALIDARG;
        if (inner_) return inner_->GetAllVolumes(channelCount, volumes);
        std::copy_n(volumes_.begin(), volumes_.size(), volumes);
        return S_OK;
    }

private:
    ~SwitchableStreamVolumeProxy() {
        if (inner_) inner_->Release();
    }

    std::mutex mutex_;
    IAudioStreamVolume* inner_{};
    std::vector<float> volumes_;
    std::atomic<ULONG> references_{1};
};

class SwitchableSimpleAudioVolumeProxy final : public ISimpleAudioVolume {
public:
    explicit SwitchableSimpleAudioVolumeProxy(ISimpleAudioVolume* inner) noexcept
        : inner_(inner) {
        if (inner_) {
            (void)inner_->GetMasterVolume(&masterVolume_);
            (void)inner_->GetMute(&muted_);
        }
    }

    void DetachInner() noexcept {
        ISimpleAudioVolume* old{};
        {
            std::lock_guard lock(mutex_);
            old = inner_;
            inner_ = nullptr;
        }
        if (old) old->Release();
    }

    void ReattachInner(ISimpleAudioVolume* newInner) noexcept {
        ISimpleAudioVolume* old{};
        {
            std::lock_guard lock(mutex_);
            old = inner_;
            inner_ = newInner;
            if (inner_) {
                inner_->AddRef();
                (void)inner_->SetMasterVolume(masterVolume_, nullptr);
                (void)inner_->SetMute(muted_, nullptr);
            }
        }
        if (old) old->Release();
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** object) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!object) return E_POINTER;
        *object = nullptr;
        if (iid == __uuidof(IUnknown) || iid == __uuidof(ISimpleAudioVolume)) {
            *object = static_cast<ISimpleAudioVolume*>(this);
            AddRef();
            return S_OK;
        }
        return E_NOINTERFACE;
    }

    ULONG STDMETHODCALLTYPE AddRef() override { return ++references_; }

    ULONG STDMETHODCALLTYPE Release() override {
        if (ammod::ProcessExiting()) return 1;
        const ULONG remaining = --references_;
        if (!remaining) delete this;
        return remaining;
    }

    HRESULT STDMETHODCALLTYPE SetMasterVolume(float level, LPCGUID eventContext) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (level < 0.0f || level > 1.0f) return E_INVALIDARG;
        std::lock_guard lock(mutex_);
        masterVolume_ = level;
        return inner_ ? inner_->SetMasterVolume(level, eventContext) : S_OK;
    }

    HRESULT STDMETHODCALLTYPE GetMasterVolume(float* level) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!level) return E_POINTER;
        std::lock_guard lock(mutex_);
        if (inner_) return inner_->GetMasterVolume(level);
        *level = masterVolume_;
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE SetMute(const BOOL mute, LPCGUID eventContext) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        std::lock_guard lock(mutex_);
        muted_ = mute;
        return inner_ ? inner_->SetMute(mute, eventContext) : S_OK;
    }

    HRESULT STDMETHODCALLTYPE GetMute(BOOL* mute) override {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
        if (!mute) return E_POINTER;
        std::lock_guard lock(mutex_);
        if (inner_) return inner_->GetMute(mute);
        *mute = muted_;
        return S_OK;
    }

private:
    ~SwitchableSimpleAudioVolumeProxy() {
        if (inner_) inner_->Release();
    }

    std::mutex mutex_;
    ISimpleAudioVolume* inner_{};
    float masterVolume_{1.0f};
    BOOL muted_{FALSE};
    std::atomic<ULONG> references_{1};
};

void NativeRenderGateState::Add(NativeRenderGateProxy* proxy) noexcept {
    if (!proxy) return;
    std::lock_guard lock(mutex_);
    proxies_.push_back(proxy);
}

void NativeRenderGateState::Remove(NativeRenderGateProxy* proxy) noexcept {
    if (!proxy) return;
    std::lock_guard lock(mutex_);
    const auto it = std::find(proxies_.begin(), proxies_.end(), proxy);
    if (it != proxies_.end()) proxies_.erase(it);
}

void NativeRenderGateState::DetachAll() noexcept {
    std::lock_guard lock(mutex_);
    for (auto* proxy : proxies_) {
        if (proxy) proxy->DetachInner();
    }
}

void NativeRenderGateState::EnableShadowAll() noexcept {
    std::lock_guard lock(mutex_);
    for (auto* proxy : proxies_) {
        if (proxy) proxy->EnableShadowMode();
    }
}

void NativeRenderGateState::ReattachAll(IAudioRenderClient* newInner) noexcept {
    std::lock_guard lock(mutex_);
    for (auto* proxy : proxies_) {
        if (proxy) proxy->ReattachInner(newInner);
    }
}

void NativeRenderGateProxy::DetachInner() noexcept {
    std::unique_lock lock(innerMutex_);
    // Handoff must leave an outstanding software transaction intact.
    if (!inner_) return;
    // The handoff callback can run on a control thread while Apple's render
    // thread is between GetBuffer and ReleaseBuffer. Divert new calls to the
    // private shadow surface, wait for the one real endpoint packet to return,
    // and only then release the inner render service. Releasing it earlier
    // makes the next ReleaseBuffer land on a dead ownership state and can make
    // AMPLibraryAgent fast-fail with STATUS_STACK_BUFFER_OVERRUN.
    handoffPending_ = true;
    drainCv_.wait(lock, [this] { return !nativeBufferInFlight_; });
    // The real packet was returned by its owner before this wait completed.
    // A new shadow packet may already be reserved; it is not an inner packet
    // and must not be released to WASAPI or forgotten during the cutover.
    inner_->Release();
    inner_ = nullptr;
    shadowMode_ = true;
    handoffPending_ = false;
}

void NativeRenderGateProxy::EnableShadowMode() noexcept {
    std::lock_guard lock(innerMutex_);
    shadowMode_ = true;
    handoffPending_ = false;
}

void NativeRenderGateProxy::ReattachInner(IAudioRenderClient* newInner) noexcept {
    IAudioRenderClient* old{};
    {
        std::lock_guard lock(innerMutex_);
        old = inner_;
        inner_ = newInner;
        if (inner_) inner_->AddRef();
        shadowMode_ = (inner_ == nullptr);
        handoffPending_ = false;
    }
    if (old) old->Release();
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::QueryInterface(REFIID iid, void** object) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    if (!object) return E_POINTER;
    *object = nullptr;
    if (iid == __uuidof(IUnknown) || iid == __uuidof(IAudioClient)) {
        *object = static_cast<IAudioClient*>(this);
    } else if (iid == __uuidof(IAudioClient2) && supports2_) {
        *object = static_cast<IAudioClient2*>(this);
    } else if (iid == __uuidof(IAudioClient3) && supports3_) {
        *object = static_cast<IAudioClient3*>(this);
    } else {
        std::lock_guard lock(innerMutex_);
        return inner_ ? inner_->QueryInterface(iid, object) : E_NOINTERFACE;
    }
    AddRef();
    return S_OK;
}

ULONG STDMETHODCALLTYPE NativeAudioClientProxy::Release() {
        if (ammod::ProcessExiting()) return 1;
    const ULONG remaining = --references_;
    if (!remaining) delete this;
    return remaining;
}

void NativeAudioClientProxy::SaveSharedInitParamsLocked(
    bool isClient3, DWORD flags, REFERENCE_TIME duration, REFERENCE_TIME periodicity,
    UINT32 periodFrames, const WAVEFORMATEX* format, LPCGUID sessionGuid) noexcept {
    if (!format) return;
    const std::size_t formatSize = sizeof(WAVEFORMATEX) + format->cbSize;
    try {
        savedFormatBytes_.resize(formatSize);
        std::memcpy(savedFormatBytes_.data(), format, formatSize);
        softwareBuffer_ = std::make_shared<SoftwareRenderBuffer>(
            format->nSamplesPerSec, SoftwareBufferFrames(format->nSamplesPerSec));
    } catch (...) {
        return;
    }
    savedInitValid_ = true;
    savedIsClient3_ = isClient3;
    savedFlags_ = flags;
    savedDuration_ = duration;
    savedPeriodicity_ = periodicity;
    savedPeriodFrames_ = periodFrames;
    savedHasSessionGuid_ = sessionGuid != nullptr;
    savedSessionGuid_ = sessionGuid ? *sessionGuid : GUID_NULL;
    pumpSampleRate_ = format->nSamplesPerSec;
    pumpQuantumFrames_ = SoftwareQuantumFrames(pumpSampleRate_);
    pumpBufferFrames_ = SoftwareBufferFrames(pumpSampleRate_);
    pumpEventDriven_ = (flags & AUDCLNT_STREAMFLAGS_EVENTCALLBACK) != 0;
    blockAlign_.store(format->nBlockAlign, std::memory_order_release);
    if (pumpClock_) pumpClock_->SetSoftwareBuffer(softwareBuffer_);
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::Initialize(
    AUDCLNT_SHAREMODE shareMode, DWORD flags, REFERENCE_TIME duration,
    REFERENCE_TIME periodicity, const WAVEFORMATEX* format, LPCGUID sessionGuid) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    HRESULT result = AUDCLNT_E_NOT_INITIALIZED;
    {
        std::lock_guard control(controlMutex_);
        std::lock_guard lock(innerMutex_);
        if (pumpMode_) {
            result = AUDCLNT_E_ALREADY_INITIALIZED;
        } else if (inner_) {
            // Pass directly through to real Windows WASAPI shared mode! Only
            // switch to the shadow pump during PrepareForExclusiveHandoff so
            // Dolby Atmos, mono, disabled exclusive, and failed handoffs stay
            // 100% audible with zero silent black-hole regressions.
            result = inner_->Initialize(shareMode, flags, duration, periodicity,
                                        format, sessionGuid);
            if (SUCCEEDED(result) && shareMode == AUDCLNT_SHAREMODE_SHARED &&
                IsUsableSharedFormat(format)) {
                SaveSharedInitParamsLocked(false, flags, duration, periodicity, 0,
                                           format, sessionGuid);
            }
        }
    }
    if (SUCCEEDED(result) && format) {
        blockAlign_.store(format->nBlockAlign, std::memory_order_release);
    }
    if (callbacks_.onInitialize) {
        callbacks_.onInitialize(callbacks_.context, this, endpoint_.c_str(), shareMode,
                                 flags, format, result);
    }
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::GetBufferSize(UINT32* frames) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    HRESULT result = AUDCLNT_E_NOT_INITIALIZED;
    {
        std::lock_guard lock(innerMutex_);
        if (pumpMode_) {
            if (!frames) result = E_POINTER;
            else {
                *frames = pumpBufferFrames_;
                result = pumpBufferFrames_ != 0 ? S_OK : AUDCLNT_E_NOT_INITIALIZED;
            }
        } else if (inner_) {
            result = inner_->GetBufferSize(frames);
        }
    }
    Trace(L"GetBufferSize", result);
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::GetStreamLatency(REFERENCE_TIME* latency) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    HRESULT result = AUDCLNT_E_NOT_INITIALIZED;
    {
        std::lock_guard lock(innerMutex_);
        if (pumpMode_) {
            if (!latency) result = E_POINTER;
            else {
                *latency = kSoftwareBufferDuration;
                result = S_OK;
            }
        } else {
            result = inner_ ? inner_->GetStreamLatency(latency) : AUDCLNT_E_NOT_INITIALIZED;
        }
    }
    Trace(L"GetStreamLatency", result);
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::GetCurrentPadding(UINT32* frames) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    HRESULT result = AUDCLNT_E_NOT_INITIALIZED;
    {
        std::lock_guard lock(innerMutex_);
        if (pumpMode_) {
            if (!frames) result = E_POINTER;
            else {
                *frames = softwareBuffer_->Padding();
                result = pumpBufferFrames_ != 0 && pumpQuantumFrames_ != 0
                    ? S_OK : AUDCLNT_E_NOT_INITIALIZED;
            }
        } else if (inner_) {
            result = inner_->GetCurrentPadding(frames);
        }
    }
    Trace(L"GetCurrentPadding", result);
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::IsFormatSupported(
    AUDCLNT_SHAREMODE mode, const WAVEFORMATEX* format, WAVEFORMATEX** closest) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    HRESULT result = AUDCLNT_E_NOT_INITIALIZED;
    {
        std::lock_guard lock(innerMutex_);
        if (pumpMode_ && mode == AUDCLNT_SHAREMODE_SHARED) {
            if (!format) {
                result = E_POINTER;
            } else if (IsUsableSharedFormat(format)) {
                if (closest) *closest = nullptr;
                result = S_OK;
            } else {
                result = AUDCLNT_E_UNSUPPORTED_FORMAT;
            }
        } else if (inner_) {
            result = inner_->IsFormatSupported(mode, format, closest);
        }
    }
    Trace(L"IsFormatSupported", result);
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::GetMixFormat(WAVEFORMATEX** format) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    HRESULT result = AUDCLNT_E_NOT_INITIALIZED;
    {
        std::lock_guard lock(innerMutex_);
        if (!pumpMode_ && inner_) {
            result = inner_->GetMixFormat(format);
        } else {
            result = AllocateSoftwareMixFormat(
                format, pumpSampleRate_ ? pumpSampleRate_ : kDefaultSoftwareSampleRate);
        }
    }
    Trace(L"GetMixFormat", result);
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::GetDevicePeriod(
    REFERENCE_TIME* defaultPeriod, REFERENCE_TIME* minimumPeriod) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    HRESULT result = S_OK;
    {
        std::lock_guard lock(innerMutex_);
        if (!pumpMode_ && inner_) {
            result = inner_->GetDevicePeriod(defaultPeriod, minimumPeriod);
        } else if (!defaultPeriod && !minimumPeriod) {
            result = E_POINTER;
        } else {
            if (defaultPeriod) *defaultPeriod = kSoftwareEnginePeriod;
            if (minimumPeriod) *minimumPeriod = kSoftwareEnginePeriod;
        }
    }
    Trace(L"GetDevicePeriod", result);
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::Start() {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    HRESULT result = AUDCLNT_E_NOT_INITIALIZED;
    {
        std::lock_guard control(controlMutex_);
        bool needPump = false;
        {
            std::lock_guard lock(innerMutex_);
            if (pumpMode_) {
                result = softwareBuffer_ ? softwareBuffer_->Start() : AUDCLNT_E_NOT_INITIALIZED;
                pumpStarted_ = SUCCEEDED(result) || pumpStarted_;
                needPump = SUCCEEDED(result);
            } else if (inner_) {
                result = inner_->Start();
            }
            if (SUCCEEDED(result)) clientStarted_ = true;
        }
        if (needPump) {
            result = StartPumpThread();
            if (FAILED(result)) {
                std::lock_guard lock(innerMutex_);
                if (softwareBuffer_) softwareBuffer_->Stop();
                pumpStarted_ = false;
                clientStarted_ = false;
            }
        }
    }
    if (callbacks_.onStart) callbacks_.onStart(callbacks_.context, this, result);
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::Stop() {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    if (callbacks_.beforeStop) {
        (void)callbacks_.beforeStop(callbacks_.context, this);
    }

    HRESULT result = AUDCLNT_E_NOT_INITIALIZED;
    {
        std::lock_guard control(controlMutex_);
        bool wasPump = false;
        {
            std::lock_guard lock(innerMutex_);
            wasPump = pumpMode_;
            if (pumpMode_) {
                if (softwareBuffer_) softwareBuffer_->Stop();
                pumpStarted_ = false;
                result = S_OK;
            } else if (inner_) {
                result = inner_->Stop();
            }
            clientStarted_ = false;
        }
        if (wasPump) StopPumpThread();
    }
    if (callbacks_.onStop) callbacks_.onStop(callbacks_.context, this, result);
    Trace(L"Stop", result);
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::Reset() {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    HRESULT result = AUDCLNT_E_NOT_INITIALIZED;
    {
        std::lock_guard control(controlMutex_);
        std::lock_guard lock(innerMutex_);
        if (pumpMode_) {
            result = softwareBuffer_ ? softwareBuffer_->Reset() : AUDCLNT_E_NOT_INITIALIZED;
        } else if (inner_) {
            result = inner_->Reset();
        }
    }
    if (callbacks_.onReset) callbacks_.onReset(callbacks_.context, this, result);
    Trace(L"Reset", result);
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::SetEventHandle(HANDLE eventHandle) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    HRESULT result = AUDCLNT_E_NOT_INITIALIZED;
    {
        std::lock_guard lock(innerMutex_);
        // Always record the handle so PrepareForExclusiveHandoff and
        // RestoreNativeSharedMode both retain Apple's exact event handle.
        pumpEvent_.store(eventHandle, std::memory_order_release);
        if (pumpMode_) {
            result = eventHandle ? S_OK : E_INVALIDARG;
        } else if (inner_) {
            result = inner_->SetEventHandle(eventHandle);
        }
    }
    Trace(L"SetEventHandle", result);
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::GetService(REFIID iid, void** service) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    if (!service) {
        TraceService(iid, E_POINTER);
        return E_POINTER;
    }
    *service = nullptr;
    const wchar_t* serviceName =
        iid == __uuidof(IAudioRenderClient) ? L"GetService[IAudioRenderClient]" :
        iid == __uuidof(IAudioClock) ? L"GetService[IAudioClock]" :
        iid == __uuidof(IAudioStreamVolume) ? L"GetService[IAudioStreamVolume]" :
        iid == __uuidof(ISimpleAudioVolume) ? L"GetService[ISimpleAudioVolume]" :
        iid == __uuidof(IAudioSessionControl) ? L"GetService[IAudioSessionControl]" :
        iid == __uuidof(IAudioSessionControl2) ? L"GetService[IAudioSessionControl2]" :
        L"GetService[other]";
    HRESULT result = AUDCLNT_E_NOT_INITIALIZED;
    bool createRenderProxy = false;
    bool renderShadow = false;
    IAudioRenderClient* rawRender{};
    {
        std::lock_guard lock(innerMutex_);
        if (iid == __uuidof(IAudioRenderClient)) {
            if (pumpMode_) {
                result = S_OK;
                createRenderProxy = true;
                renderShadow = true;
            } else if (inner_) {
                void* obj{};
                result = inner_->GetService(iid, &obj);
                if (SUCCEEDED(result) && obj) {
                    rawRender = static_cast<IAudioRenderClient*>(obj);
                    createRenderProxy = true;
                    renderShadow = false;
                }
            }
        } else if (iid == __uuidof(IAudioClock)) {
            if (!pumpClock_) {
                IAudioClock* innerClock{};
                if (!pumpMode_ && inner_) {
                    void* obj{};
                    if (SUCCEEDED(inner_->GetService(iid, &obj)) && obj) {
                        innerClock = static_cast<IAudioClock*>(obj);
                    }
                }
                if (innerClock || softwareBuffer_) {
                    pumpClock_ = new (std::nothrow) SwitchableAudioClockProxy(
                        innerClock, softwareBuffer_);
                    if (!pumpClock_ && innerClock) innerClock->Release();
                }
            }
            if (pumpClock_) {
                pumpClock_->AddRef();
                *service = static_cast<IAudioClock*>(pumpClock_);
                result = S_OK;
            } else {
                result = AUDCLNT_E_NOT_INITIALIZED;
            }
        } else if (iid == __uuidof(IAudioStreamVolume)) {
            if (!pumpVolume_) {
                IAudioStreamVolume* innerVol{};
                if (!pumpMode_ && inner_) {
                    void* obj{};
                    if (SUCCEEDED(inner_->GetService(iid, &obj)) && obj) {
                        innerVol = static_cast<IAudioStreamVolume*>(obj);
                    }
                }
                pumpVolume_ = new (std::nothrow) SwitchableStreamVolumeProxy(innerVol);
                if (!pumpVolume_ && innerVol) innerVol->Release();
            }
            if (pumpVolume_) {
                pumpVolume_->AddRef();
                *service = static_cast<IAudioStreamVolume*>(pumpVolume_);
                result = S_OK;
            } else {
                result = E_OUTOFMEMORY;
            }
        } else if (iid == __uuidof(ISimpleAudioVolume)) {
            if (!pumpSimpleVolume_) {
                ISimpleAudioVolume* innerSimple{};
                if (!pumpMode_ && inner_) {
                    void* obj{};
                    if (SUCCEEDED(inner_->GetService(iid, &obj)) && obj) {
                        innerSimple = static_cast<ISimpleAudioVolume*>(obj);
                    }
                }
                pumpSimpleVolume_ = new (std::nothrow) SwitchableSimpleAudioVolumeProxy(innerSimple);
                if (!pumpSimpleVolume_ && innerSimple) innerSimple->Release();
            }
            if (pumpSimpleVolume_) {
                pumpSimpleVolume_->AddRef();
                *service = static_cast<ISimpleAudioVolume*>(pumpSimpleVolume_);
                result = S_OK;
            } else {
                result = E_OUTOFMEMORY;
            }
        } else if (iid == __uuidof(IAudioSessionControl) ||
                   iid == __uuidof(IAudioSessionControl2)) {
            if (!pumpSession_) pumpSession_ = new (std::nothrow) PumpSessionControl();
            if (pumpSession_) {
                pumpSession_->AddRef();
                *service = iid == __uuidof(IAudioSessionControl2)
                    ? static_cast<IAudioSessionControl2*>(pumpSession_)
                    : static_cast<IAudioSessionControl*>(pumpSession_);
                result = S_OK;
            } else {
                result = E_OUTOFMEMORY;
            }
        } else if (inner_) {
            result = inner_->GetService(iid, service);
        }
    }
    if (createRenderProxy) {
        auto* proxy = new (std::nothrow) NativeRenderGateProxy(
            rawRender, callbacks_, this, blockAlign_.load(std::memory_order_acquire),
            renderState_, softwareBuffer_);
        if (!proxy) {
            if (rawRender) rawRender->Release();
            TraceService(iid, E_OUTOFMEMORY);
            Trace(serviceName, E_OUTOFMEMORY);
            return E_OUTOFMEMORY;
        }
        if (renderShadow) proxy->EnableShadowMode();
        *service = static_cast<IAudioRenderClient*>(proxy);
        TraceService(iid, S_OK);
        Trace(serviceName, S_OK);
        return S_OK;
    }
    TraceService(iid, result);
    Trace(serviceName, result);
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::IsOffloadCapable(
    AUDIO_STREAM_CATEGORY category, BOOL* capable) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    auto* client = Inner2();
    if (!client) return E_NOINTERFACE;
    const HRESULT result = client->IsOffloadCapable(category, capable);
    client->Release();
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::SetClientProperties(
    const AudioClientProperties* properties) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    auto* client = Inner2();
    if (!client) return E_NOINTERFACE;
    const HRESULT result = client->SetClientProperties(properties);
    client->Release();
    return result;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::GetBufferSizeLimits(
    const WAVEFORMATEX* format, BOOL eventDriven, REFERENCE_TIME* minimum,
    REFERENCE_TIME* maximum) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    if (auto* client = Inner2()) {
        const HRESULT result = client->GetBufferSizeLimits(format, eventDriven, minimum, maximum);
        client->Release();
        return result;
    }
    if (IsUsableSharedFormat(format)) {
        if (!minimum || !maximum) return E_POINTER;
        (void)eventDriven;
        *minimum = kSoftwareEnginePeriod;
        *maximum = kSoftwareBufferDuration;
        return S_OK;
    }
    return E_NOINTERFACE;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::GetSharedModeEnginePeriod(
    const WAVEFORMATEX* format, UINT32* defaultFrames, UINT32* fundamentalFrames,
    UINT32* minimumFrames, UINT32* maximumFrames) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    if (auto* client3 = Inner3()) {
        const HRESULT result = client3->GetSharedModeEnginePeriod(
            format, defaultFrames, fundamentalFrames, minimumFrames, maximumFrames);
        client3->Release();
        return result;
    }
    if (!format || !defaultFrames || !fundamentalFrames || !minimumFrames || !maximumFrames) {
        return E_POINTER;
    }
    if (!IsUsableSharedFormat(format)) return AUDCLNT_E_UNSUPPORTED_FORMAT;
    const auto quantum = SoftwareQuantumFrames(format->nSamplesPerSec);
    *defaultFrames = quantum;
    *fundamentalFrames = quantum;
    *minimumFrames = quantum;
    *maximumFrames = quantum;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::GetCurrentSharedModeEnginePeriod(
    WAVEFORMATEX** format, UINT32* frames) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    if (auto* client3 = Inner3()) {
        const HRESULT result = client3->GetCurrentSharedModeEnginePeriod(format, frames);
        client3->Release();
        return result;
    }
    if (!format || !frames) return E_POINTER;
    UINT32 sampleRate{};
    {
        std::lock_guard lock(innerMutex_);
        sampleRate = pumpSampleRate_ ? pumpSampleRate_ : kDefaultSoftwareSampleRate;
    }
    const HRESULT result = AllocateSoftwareMixFormat(format, sampleRate);
    if (FAILED(result)) return result;
    *frames = SoftwareQuantumFrames(sampleRate);
    return S_OK;
}

HRESULT STDMETHODCALLTYPE NativeAudioClientProxy::InitializeSharedAudioStream(
    DWORD flags, UINT32 periodFrames, const WAVEFORMATEX* format, LPCGUID sessionGuid) {
        if (ammod::ProcessExiting()) return AUDCLNT_E_SERVICE_NOT_RUNNING;
    if (!format) return E_POINTER;
    HRESULT result = AUDCLNT_E_NOT_INITIALIZED;
    {
        std::lock_guard control(controlMutex_);
        IAudioClient3* client3{};
        {
            std::lock_guard lock(innerMutex_);
            if (pumpMode_) {
                result = AUDCLNT_E_ALREADY_INITIALIZED;
            } else if (inner_ && supports3_) {
                (void)inner_->QueryInterface(
                    __uuidof(IAudioClient3), reinterpret_cast<void**>(&client3));
            }
        }
        if (client3) {
            result = client3->InitializeSharedAudioStream(flags, periodFrames, format, sessionGuid);
            client3->Release();
            if (SUCCEEDED(result) && IsUsableSharedFormat(format)) {
                std::lock_guard lock(innerMutex_);
                SaveSharedInitParamsLocked(true, flags, kSoftwareBufferDuration, 0,
                                           periodFrames, format, sessionGuid);
            }
        } else if (result == AUDCLNT_E_NOT_INITIALIZED) {
            return Initialize(AUDCLNT_SHAREMODE_SHARED, flags, kSoftwareBufferDuration, 0,
                              format, sessionGuid);
        }
    }
    if (SUCCEEDED(result)) {
        blockAlign_.store(format->nBlockAlign, std::memory_order_release);
    }
    if (callbacks_.onInitialize) {
        callbacks_.onInitialize(callbacks_.context, this, endpoint_.c_str(),
                                 AUDCLNT_SHAREMODE_SHARED, flags, format, result);
    }
    return result;
}

IAudioClient2* NativeAudioClientProxy::Inner2() const noexcept {
    std::lock_guard lock(innerMutex_);
    if (pumpMode_ || !inner_ || !supports2_) return nullptr;
    IAudioClient2* client{};
    return SUCCEEDED(inner_->QueryInterface(
        __uuidof(IAudioClient2), reinterpret_cast<void**>(&client))) ? client : nullptr;
}

IAudioClient3* NativeAudioClientProxy::Inner3() const noexcept {
    std::lock_guard lock(innerMutex_);
    if (pumpMode_ || !inner_ || !supports3_) return nullptr;
    IAudioClient3* client{};
    return SUCCEEDED(inner_->QueryInterface(
        __uuidof(IAudioClient3), reinterpret_cast<void**>(&client))) ? client : nullptr;
}

void NativeAudioClientProxy::Trace(const wchar_t* method, HRESULT result) noexcept {
    if (callbacks_.onMethod) callbacks_.onMethod(callbacks_.context, this, method, result);
}

void NativeAudioClientProxy::TraceService(REFIID iid, HRESULT result) noexcept {
    if (callbacks_.onService) callbacks_.onService(callbacks_.context, this, iid, result);
}

NativeAudioClientProxy::~NativeAudioClientProxy() {
    if (callbacks_.onDestroy) callbacks_.onDestroy(callbacks_.context, this);
    if (softwareBuffer_) softwareBuffer_->Stop();
    StopPumpThread();
    IAudioClient* inner{};
    IMMDevice* device{};
    {
        std::lock_guard lock(innerMutex_);
        inner = inner_;
        inner_ = nullptr;
        device = device_;
        device_ = nullptr;
    }
    if (inner) inner->Release();
    if (device) device->Release();
    if (pumpClock_) {
        pumpClock_->DetachInner();
        pumpClock_->Release();
        pumpClock_ = nullptr;
    }
    if (pumpVolume_) {
        pumpVolume_->DetachInner();
        pumpVolume_->Release();
        pumpVolume_ = nullptr;
    }
    if (pumpSimpleVolume_) {
        pumpSimpleVolume_->DetachInner();
        pumpSimpleVolume_->Release();
        pumpSimpleVolume_ = nullptr;
    }
    if (pumpSession_) {
        pumpSession_->Release();
        pumpSession_ = nullptr;
    }
}

DWORD WINAPI NativeAudioClientProxy::PumpThreadThunk(void* context) noexcept {
    auto* self = static_cast<NativeAudioClientProxy*>(context);
    if (!self) return 0;

    const HANDLE stop = self->pumpStopEvent_;
    if (!stop) return 0;

    DWORD mmcssIndex = 0;
    HANDLE mmcss = AvSetMmThreadCharacteristicsW(L"Pro Audio", &mmcssIndex);
    if (!mmcss) mmcss = AvSetMmThreadCharacteristicsW(L"Audio", &mmcssIndex);
    if (mmcss) (void)AvSetMmThreadPriority(mmcss, AVRT_PRIORITY_CRITICAL);

    const HANDLE timer = self->pumpTimer_;
    LARGE_INTEGER qpcFreqLi{};
    QueryPerformanceFrequency(&qpcFreqLi);
    const std::int64_t qpcFreq = qpcFreqLi.QuadPart > 0 ? qpcFreqLi.QuadPart : 10'000'000;
    const double nominalQuantumTicks = static_cast<double>(qpcFreq) * 0.010; // exact 10.000 ms

    LARGE_INTEGER nowLi{};
    QueryPerformanceCounter(&nowLi);
    double nextDeadlineQpc = static_cast<double>(nowLi.QuadPart);

    // Gentle crystal-rate tracking against the physical WASAPI exclusive DAC.
    // Bounded to +/-0.2% (+/-20 us per 10ms quantum) so CAWASAPIEngine stays
    // locked to the physical DAC crystal over 1000+ hours with zero watermark
    // rate distortion and zero risk of tripping CoreMedia's +/-100ms filter.
    bool dacTrackActive = false;
    std::uint64_t dacTrackGen = 0;
    double dacBaseHeardSec = 0.0;
    std::uint64_t dacTrackTicks = 0;

    const HANDLE waitHandles[] = {stop, timer};
    for (;;) {
        double quantumTicks = nominalQuantumTicks;
        const bool lowWaterRescue =
            self->callbacks_.pumpPeriodMs &&
            self->callbacks_.pumpPeriodMs(self->callbacks_.context) < 10u;
        if (lowWaterRescue) {
            // Gentle +4% refill (9.600ms quantum) only when PcmQueue falls below
            // 450ms (e.g. after extreme rapid pause/resume spam). Refills safely
            // without ever tripping CoreMedia's +/-100ms anomaly rejection.
            quantumTicks = static_cast<double>(qpcFreq) * 0.0096;
            dacTrackActive = false;
        } else if (self->callbacks_.clockFeed) {
            if (const auto* feed = self->callbacks_.clockFeed(self->callbacks_.context)) {
                WasapiClockSnapshot snap{};
                LARGE_INTEGER curLi{};
                QueryPerformanceCounter(&curLi);
                double heardSec = 0.0;
                if (feed->TryRead(snap) && snap.running && snap.positionValid &&
                    ComputeHeardSeconds(snap, curLi.QuadPart, heardSec)) {
                    if (!dacTrackActive || snap.mediaGeneration != dacTrackGen) {
                        dacTrackActive = true;
                        dacTrackGen = snap.mediaGeneration;
                        dacBaseHeardSec = heardSec;
                        dacTrackTicks = 0;
                    } else {
                        const double dacElapsedSec = heardSec - dacBaseHeardSec;
                        const double pumpElapsedSec = static_cast<double>(dacTrackTicks) * 0.010;
                        const double phaseErrSec = pumpElapsedSec - dacElapsedSec;
                        // Positive phaseErrSec => pump slightly ahead of DAC => lengthen quantum.
                        // Clamped to +/-20 us per 10ms quantum (+/-0.2% max rate nudge).
                        const double adjustSec = std::clamp(phaseErrSec * 0.02, -0.000020, 0.000020);
                        quantumTicks = nominalQuantumTicks + adjustSec * static_cast<double>(qpcFreq);
                    }
                } else {
                    dacTrackActive = false;
                }
            }
        }

        nextDeadlineQpc += quantumTicks;
        QueryPerformanceCounter(&nowLi);
        const double remainingTicks = nextDeadlineQpc - static_cast<double>(nowLi.QuadPart);
        // If the thread was delayed more than 50ms by OS sleep/debugger, re-anchor
        // instead of bursting rapid ticks.
        if (remainingTicks < -static_cast<double>(qpcFreq) * 0.050) {
            nextDeadlineQpc = static_cast<double>(nowLi.QuadPart);
        } else if (remainingTicks > 0.0) {
            const auto wait100ns = static_cast<LONGLONG>(
                (remainingTicks * 10'000'000.0) / static_cast<double>(qpcFreq));
            if (wait100ns > 0) {
                LARGE_INTEGER dueTime{};
                dueTime.QuadPart = -wait100ns;
                if (!SetWaitableTimer(timer, &dueTime, 0, nullptr, nullptr, FALSE)) break;
                const DWORD waitResult = WaitForMultipleObjects(
                    ARRAYSIZE(waitHandles), waitHandles, FALSE, INFINITE);
                if (waitResult == WAIT_OBJECT_0) break;
                if (waitResult != WAIT_OBJECT_0 + 1) break;
            }
        } else if (WaitForSingleObject(stop, 0) == WAIT_OBJECT_0) {
            break;
        }

        self->softwareBuffer_->Tick();
        if (dacTrackActive) ++dacTrackTicks;
        const auto eventHandle = self->pumpEvent_.load(std::memory_order_acquire);
        if (eventHandle) SetEvent(eventHandle);
    }

    CancelWaitableTimer(timer);
    if (mmcss) AvRevertMmThreadCharacteristics(mmcss);
    return 0;
}

HRESULT NativeAudioClientProxy::StartPumpThread() noexcept {
    std::lock_guard lock(innerMutex_);
    if (!pumpMode_ || pumpThread_) return S_OK;
    if (pumpEventDriven_ && !pumpEvent_.load(std::memory_order_acquire)) return AUDCLNT_E_EVENTHANDLE_NOT_SET;
    pumpStopEvent_ = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (!pumpStopEvent_) return HRESULT_FROM_WIN32(GetLastError());
    pumpTimer_ = CreateWaitableTimerExW(nullptr, nullptr, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                                      TIMER_MODIFY_STATE | SYNCHRONIZE);
    if (!pumpTimer_) pumpTimer_ = CreateWaitableTimerW(nullptr, FALSE, nullptr);
    if (!pumpTimer_) {
        const auto error = HRESULT_FROM_WIN32(GetLastError());
        CloseHandle(pumpStopEvent_);
        pumpStopEvent_ = nullptr;
        return error;
    }
    pumpThread_ = CreateThread(nullptr, 0, &NativeAudioClientProxy::PumpThreadThunk,
                               this, 0, nullptr);
    if (!pumpThread_) {
        const auto error = HRESULT_FROM_WIN32(GetLastError());
        CloseHandle(pumpTimer_);
        pumpTimer_ = nullptr;
        CloseHandle(pumpStopEvent_);
        pumpStopEvent_ = nullptr;
        return error;
    }
    return S_OK;
}

void NativeAudioClientProxy::StopPumpThread() noexcept {
    HANDLE stop{};
    HANDLE thread{};
    {
        std::lock_guard lock(innerMutex_);
        stop = pumpStopEvent_;
        thread = pumpThread_;
    }
    if (stop) SetEvent(stop);
    if (thread) WaitForSingleObject(thread, INFINITE);
    {
        std::lock_guard lock(innerMutex_);
        if (pumpThread_ == thread) pumpThread_ = nullptr;
        if (pumpStopEvent_ == stop) pumpStopEvent_ = nullptr;
    }
    if (thread) CloseHandle(thread);
    if (stop) CloseHandle(stop);
    if (pumpTimer_) { CloseHandle(pumpTimer_); pumpTimer_ = nullptr; }
}

HRESULT NativeAudioClientProxy::PrepareForExclusiveHandoff() noexcept {
    std::lock_guard control(controlMutex_);
    bool shouldStartPump = false;
    {
        std::lock_guard lock(innerMutex_);
        if (pumpSampleRate_ == 0 || pumpQuantumFrames_ == 0 || pumpBufferFrames_ == 0 ||
            blockAlign_.load(std::memory_order_acquire) == 0 || !softwareBuffer_) {
            return AUDCLNT_E_NOT_INITIALIZED;
        }
        shouldStartPump = clientStarted_;
    }

    // Stop the physical shared stream and detach every child service proxy
    // before releasing inner_, so zero endpoint COM references remain when
    // WasapiExclusiveSink opens exclusive mode.
    IAudioClient* inner{};
    {
        std::lock_guard lock(innerMutex_);
        inner = inner_;
    }
    if (inner) (void)inner->Stop();
    renderState_->DetachAll();
    {
        std::lock_guard lock(innerMutex_);
        if (pumpClock_) pumpClock_->DetachInner();
        if (pumpVolume_) pumpVolume_->DetachInner();
        if (pumpSimpleVolume_) pumpSimpleVolume_->DetachInner();
        inner = inner_;
        inner_ = nullptr;
        pumpMode_ = true;
        if (shouldStartPump && softwareBuffer_) {
            (void)softwareBuffer_->Start();
            pumpStarted_ = true;
        }
    }
    if (inner) inner->Release();
    renderState_->EnableShadowAll();
    if (shouldStartPump) {
        const HRESULT pumpHr = StartPumpThread();
        if (FAILED(pumpHr)) return pumpHr;
    }
    return S_OK;
}

void NativeAudioClientProxy::FinalizeExclusiveHandoff() noexcept {
    renderState_->DetachAll();
    IAudioClient* inner{};
    {
        std::lock_guard lock(innerMutex_);
        if (pumpClock_) pumpClock_->DetachInner();
        if (pumpVolume_) pumpVolume_->DetachInner();
        if (pumpSimpleVolume_) pumpSimpleVolume_->DetachInner();
        inner = inner_;
        inner_ = nullptr;
    }
    if (inner) inner->Release();
}

HRESULT NativeAudioClientProxy::RestoreNativeSharedMode() noexcept {
    std::lock_guard control(controlMutex_);
    IMMDevice* device{};
    bool needStart = false;
    bool isClient3 = false;
    DWORD flags = 0;
    REFERENCE_TIME duration = 0;
    REFERENCE_TIME periodicity = 0;
    UINT32 periodFrames = 0;
    bool hasGuid = false;
    GUID sessionGuid = GUID_NULL;
    bool eventDriven = false;
    std::vector<BYTE> formatBytes;
    {
        std::lock_guard lock(innerMutex_);
        if (!pumpMode_ && inner_) {
            if (clientStarted_) (void)inner_->Start();
            return S_OK;
        }
        if (!device_ || !savedInitValid_ || savedFormatBytes_.size() < sizeof(WAVEFORMATEX)) {
            return AUDCLNT_E_NOT_INITIALIZED;
        }
        device = device_;
        device->AddRef();
        needStart = clientStarted_;
        isClient3 = savedIsClient3_;
        flags = savedFlags_;
        duration = savedDuration_;
        periodicity = savedPeriodicity_;
        periodFrames = savedPeriodFrames_;
        hasGuid = savedHasSessionGuid_;
        sessionGuid = savedSessionGuid_;
        eventDriven = pumpEventDriven_;
        formatBytes = savedFormatBytes_;
        if (softwareBuffer_) softwareBuffer_->Stop();
        pumpStarted_ = false;
    }

    StopPumpThread();

    const auto* wfx = reinterpret_cast<const WAVEFORMATEX*>(formatBytes.data());
    const LPCGUID guidPtr = hasGuid ? &sessionGuid : nullptr;
    IAudioClient* newClient{};
    HRESULT hr = E_FAIL;
    {
        ScopedNativeProxyBypass bypass;
        for (int attempt = 0; attempt < 6; ++attempt) {
            if (attempt > 0) Sleep(30);
            hr = device->Activate(__uuidof(IAudioClient), CLSCTX_INPROC_SERVER, nullptr,
                                  reinterpret_cast<void**>(&newClient));
            if (FAILED(hr) || !newClient) {
                newClient = nullptr;
                if (hr == AUDCLNT_E_DEVICE_IN_USE) continue;
                break;
            }
            if (isClient3) {
                IAudioClient3* c3{};
                if (SUCCEEDED(newClient->QueryInterface(
                        __uuidof(IAudioClient3), reinterpret_cast<void**>(&c3))) && c3) {
                    hr = c3->InitializeSharedAudioStream(flags, periodFrames, wfx, guidPtr);
                    c3->Release();
                } else {
                    hr = newClient->Initialize(AUDCLNT_SHAREMODE_SHARED, flags,
                                               duration ? duration : kSoftwareBufferDuration,
                                               0, wfx, guidPtr);
                }
            } else {
                hr = newClient->Initialize(AUDCLNT_SHAREMODE_SHARED, flags, duration,
                                           periodicity, wfx, guidPtr);
            }
            if (SUCCEEDED(hr)) break;
            newClient->Release();
            newClient = nullptr;
            if (hr != AUDCLNT_E_DEVICE_IN_USE) break;
        }
    }
    device->Release();

    if (FAILED(hr) || !newClient) {
        // Keep software pump running if restoration failed (e.g. unplugged device)
        // so Apple's audio thread does not stall.
        if (needStart) {
            {
                std::lock_guard lock(innerMutex_);
                if (softwareBuffer_) (void)softwareBuffer_->Start();
                pumpStarted_ = true;
            }
            (void)StartPumpThread();
        }
        return FAILED(hr) ? hr : E_FAIL;
    }

    if (eventDriven) {
        const HANDLE ev = pumpEvent_.load(std::memory_order_acquire);
        if (ev) {
            const HRESULT evHr = newClient->SetEventHandle(ev);
            if (FAILED(evHr)) {
                newClient->Release();
                return evHr;
            }
        }
    }

    IAudioRenderClient* newRender{};
    (void)newClient->GetService(__uuidof(IAudioRenderClient), reinterpret_cast<void**>(&newRender));
    IAudioClock* newClock{};
    (void)newClient->GetService(__uuidof(IAudioClock), reinterpret_cast<void**>(&newClock));
    IAudioStreamVolume* newVol{};
    (void)newClient->GetService(__uuidof(IAudioStreamVolume), reinterpret_cast<void**>(&newVol));
    ISimpleAudioVolume* newSimple{};
    (void)newClient->GetService(__uuidof(ISimpleAudioVolume), reinterpret_cast<void**>(&newSimple));

    if (newRender) renderState_->ReattachAll(newRender);
    {
        std::lock_guard lock(innerMutex_);
        if (pumpClock_ && newClock) pumpClock_->ReattachInner(newClock);
        if (pumpVolume_ && newVol) pumpVolume_->ReattachInner(newVol);
        if (pumpSimpleVolume_ && newSimple) pumpSimpleVolume_->ReattachInner(newSimple);
        inner_ = newClient;
        pumpMode_ = false;
    }
    if (newRender) newRender->Release();
    if (newClock) newClock->Release();
    if (newVol) newVol->Release();
    if (newSimple) newSimple->Release();

    if (needStart) {
        (void)newClient->Start();
    }
    return S_OK;
}

} // namespace ammod::audio_v2

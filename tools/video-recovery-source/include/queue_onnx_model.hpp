#pragma once

#include "common.hpp"

#include <atomic>
#include <memory>
#include <mutex>

#ifndef __EMSCRIPTEN__
#include <onnxruntime_cxx_api.h>
#endif

namespace tr {

struct QueueCnnPrediction {
    Cell piece = Cell::Empty;
    float pieceConfidence = 0;
    float unclearProbability = 0;
};

#if defined(__EMSCRIPTEN__) && defined(TR_BROWSER_FULL)
class OnnxQueueModel {
public:
    OnnxQueueModel(const std::filesystem::path&, std::string&);
    bool ready() const { return ready_; }
    std::vector<QueueCnnPrediction> infer(const std::vector<float>&, std::size_t,
                                         std::string&) const;
private:
    bool ready_ = false;
};
#elif defined(__EMSCRIPTEN__)

class OnnxQueueModel {
public:
    OnnxQueueModel(const std::filesystem::path&, std::string&) {}
    bool ready() const { return false; }
    std::vector<QueueCnnPrediction> infer(const std::vector<float>&, std::size_t,
                                          std::string& error) const {
        error = "Queue ONNX inference is unavailable in the WASM build";
        return {};
    }
};

#else

class OnnxQueueModel {
public:
    // lowMemory: a second (HOLD-only) session must not grow its own CUDA
    // arena/cuDNN workspace: VRAM oversubscription made NVDEC decode 10x slower.
    OnnxQueueModel(const std::filesystem::path& modelPath, std::string& error,
                   bool lowMemory = false);
    ~OnnxQueueModel();
    OnnxQueueModel(const OnnxQueueModel&) = delete;
    OnnxQueueModel& operator=(const OnnxQueueModel&) = delete;

    bool ready() const { return session_ != nullptr; }
    std::vector<QueueCnnPrediction> infer(const std::vector<float>& images,
                                          std::size_t batch,
                                          std::string& error) const;
    // The pointer is non-owning CUDA device memory and must remain valid until
    // this synchronous I/O-binding call returns.
    std::vector<QueueCnnPrediction> inferCudaDevice(float* deviceImages,
                                                    std::size_t batch,
                                                    std::string& error) const;
    // Runs only the slots in `indices` (< batch) of a device batch, gathered
    // into an owned device buffer first; result[k] belongs to indices[k].
    // The HOLD model only needs slot 0 of each 6-slot player group: running
    // the whole batch did 6x the work (and needed the 256 MB arena splits).
    // Not thread-safe: callers hold sharedQueueHoldModelMutex().
    std::vector<QueueCnnPrediction> inferCudaDeviceSelected(
        float* deviceImages, std::size_t batch, const std::vector<std::size_t>& indices,
        std::string& error) const;

private:
    // One ORT Run on `batch` images. The public calls split the batch when a
    // low-memory session cannot fit it (see lowMemory_ / maxChunk_).
    std::vector<QueueCnnPrediction> inferOnce(const float* images, std::size_t batch,
                                              std::string& error) const;
    std::vector<QueueCnnPrediction> inferCudaDeviceOnce(float* deviceImages, std::size_t batch,
                                                        std::string& error) const;

    Ort::Env env_;
    std::unique_ptr<Ort::Session> session_;
    Ort::MemoryInfo memoryInfo_;
    // The low-memory session has a 256 MB arena (gpu_mem_limit). A whole queue
    // batch (thousands of 48x48 slots) does not fit, and every failed Run used
    // to drop the HOLD predictions silently (66k BFCArena errors in one
    // 802-match run). On failure the batch is halved and the working size kept.
    bool lowMemory_ = false;
    mutable std::atomic<std::size_t> maxChunk_{0};   // 0 = no limit known yet
    mutable float* gatherDevice_ = nullptr;          // inferCudaDeviceSelected
    mutable std::size_t gatherCapacity_ = 0;         // images
    std::string inputName_;
    std::string pieceOutputName_;
    std::string unclearOutputName_;
    mutable float* cachedCudaInput_ = nullptr;
    mutable std::size_t cachedCudaBatch_ = 0;
    mutable std::unique_ptr<Ort::Value> cachedCudaInputValue_;
    mutable std::unique_ptr<Ort::Value> cachedPieceOutputValue_;
    mutable std::unique_ptr<Ort::Value> cachedUnclearOutputValue_;
    mutable std::unique_ptr<Ort::IoBinding> cachedCudaBinding_;
    mutable std::vector<float> cachedPieceOutput_;
    mutable std::vector<float> cachedUnclearOutput_;
};

#endif

#if defined(__EMSCRIPTEN__) && defined(TR_BROWSER_FULL)
// The browser build has no second HOLD-model session (TR_QUEUE_HOLD_MODEL):
// browser_runtime.cpp returns nullptr, so recovery.cpp keeps its default path.
std::shared_ptr<OnnxQueueModel> sharedQueueHoldModel();
std::mutex& sharedQueueHoldModelMutex();
#endif

#if !defined(__EMSCRIPTEN__)
// TR_QUEUE_HOLD_MODEL: the HOLD-slot model is loaded once per process and
// shared (ORT Session::Run is thread-safe). Creating a CUDA session on every
// queue-collection call made analysis 4-5x slower. Returns nullptr when the
// variable is unset/empty or the model cannot be loaded.
std::shared_ptr<OnnxQueueModel> sharedQueueHoldModel();
// Concurrent Run() on the one shared CUDA session crashed with 2 batch
// workers, so every HOLD-model inference holds this lock.
std::mutex& sharedQueueHoldModelMutex();
#endif

} // namespace tr

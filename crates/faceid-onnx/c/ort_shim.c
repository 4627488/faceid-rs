/* Minimal C ABI shim over system /usr/include/onnxruntime/onnxruntime_c_api.h
 * so pure Rust code can run ONNX models with zero third-party crate dependencies.
 */
#include <onnxruntime_c_api.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    const OrtApi *api;
    OrtEnv *env;
    OrtSessionOptions *opts;
    OrtSession *session;
    OrtMemoryInfo *mem_info;
    OrtAllocator *allocator;
    char *input_name;
    size_t num_outputs;
    char **output_names;
} OrtRunner;

static void release_status(const OrtApi *api, OrtStatus *st) {
    if (st) api->ReleaseStatus(st);
}

OrtRunner *ort_runner_create(const char *model_path, int intra_threads) {
    const OrtApiBase *base = OrtGetApiBase();
    if (!base) return NULL;
    const OrtApi *api = base->GetApi(ORT_API_VERSION);
    if (!api) return NULL;

    OrtRunner *r = (OrtRunner *)calloc(1, sizeof(OrtRunner));
    if (!r) return NULL;
    r->api = api;

    OrtStatus *st = api->CreateEnv(ORT_LOGGING_LEVEL_ERROR, "faceid", &r->env);
    if (st) { release_status(api, st); goto fail; }

    st = api->CreateSessionOptions(&r->opts);
    if (st) { release_status(api, st); goto fail; }
    (void)api->SetIntraOpNumThreads(r->opts, intra_threads > 0 ? intra_threads : 2);
    (void)api->SetInterOpNumThreads(r->opts, 1);
    (void)api->SetSessionGraphOptimizationLevel(r->opts, ORT_ENABLE_ALL);

    st = api->CreateSession(r->env, model_path, r->opts, &r->session);
    if (st) { release_status(api, st); goto fail; }

    st = api->CreateCpuMemoryInfo(OrtArenaAllocator, OrtMemTypeDefault, &r->mem_info);
    if (st) { release_status(api, st); goto fail; }

    st = api->GetAllocatorWithDefaultOptions(&r->allocator);
    if (st) { release_status(api, st); goto fail; }

    char *in_name = NULL;
    st = api->SessionGetInputName(r->session, 0, r->allocator, &in_name);
    if (st || !in_name) { release_status(api, st); goto fail; }
    r->input_name = strdup(in_name);
    (void)api->AllocatorFree(r->allocator, in_name);

    st = api->SessionGetOutputCount(r->session, &r->num_outputs);
    if (st || r->num_outputs == 0 || r->num_outputs > 16) { release_status(api, st); goto fail; }

    r->output_names = (char **)calloc(r->num_outputs, sizeof(char *));
    if (!r->output_names) goto fail;
    for (size_t i = 0; i < r->num_outputs; i++) {
        char *oname = NULL;
        st = api->SessionGetOutputName(r->session, i, r->allocator, &oname);
        if (st || !oname) { release_status(api, st); goto fail; }
        r->output_names[i] = strdup(oname);
        (void)api->AllocatorFree(r->allocator, oname);
    }
    return r;

fail:
    if (r->output_names) {
        for (size_t i = 0; i < r->num_outputs; i++) free(r->output_names[i]);
        free(r->output_names);
    }
    free(r->input_name);
    if (r->mem_info) api->ReleaseMemoryInfo(r->mem_info);
    if (r->session) api->ReleaseSession(r->session);
    if (r->opts) api->ReleaseSessionOptions(r->opts);
    if (r->env) api->ReleaseEnv(r->env);
    free(r);
    return NULL;
}

void ort_runner_destroy(OrtRunner *r) {
    if (!r) return;
    const OrtApi *api = r->api;
    if (r->output_names) {
        for (size_t i = 0; i < r->num_outputs; i++) free(r->output_names[i]);
        free(r->output_names);
    }
    free(r->input_name);
    if (r->mem_info) api->ReleaseMemoryInfo(r->mem_info);
    if (r->session) api->ReleaseSession(r->session);
    if (r->opts) api->ReleaseSessionOptions(r->opts);
    if (r->env) api->ReleaseEnv(r->env);
    free(r);
}

size_t ort_runner_num_outputs(const OrtRunner *r) {
    return r ? r->num_outputs : 0;
}

/* Run single float32 input [1, C, H, W] and copy up to max_outputs float buffers into caller arrays.
 * Caller passes out_ptrs[num_outputs] and out_caps[num_outputs]; out_lens[i] receives actual count.
 * Returns 0 on success, negative on error.
 */
int ort_runner_run_f32(
    OrtRunner *r,
    const float *input_data,
    const int64_t *input_shape,
    size_t input_rank,
    size_t input_elems,
    float **out_ptrs,
    const size_t *out_caps,
    size_t *out_lens,
    size_t max_outputs
) {
    if (!r || !input_data || !input_shape || max_outputs < r->num_outputs) return -1;
    const OrtApi *api = r->api;

    OrtValue *in_tensor = NULL;
    OrtStatus *st = api->CreateTensorWithDataAsOrtValue(
        r->mem_info,
        (void *)input_data,
        input_elems * sizeof(float),
        input_shape,
        input_rank,
        ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT,
        &in_tensor
    );
    if (st || !in_tensor) { release_status(api, st); return -2; }

    OrtValue *outputs[16] = {0};
    const char *in_names[1] = { r->input_name };
    st = api->Run(
        r->session,
        NULL,
        in_names,
        (const OrtValue *const *)&in_tensor,
        1,
        (const char *const *)r->output_names,
        r->num_outputs,
        outputs
    );
    api->ReleaseValue(in_tensor);
    if (st) {
        release_status(api, st);
        for (size_t i = 0; i < r->num_outputs; i++) {
            if (outputs[i]) api->ReleaseValue(outputs[i]);
        }
        return -3;
    }

    int rc = 0;
    for (size_t i = 0; i < r->num_outputs; i++) {
        OrtTensorTypeAndShapeInfo *info = NULL;
        size_t count = 0;
        float *data = NULL;
        st = api->GetTensorTypeAndShape(outputs[i], &info);
        if (st || !info) { release_status(api, st); rc = -4; break; }
        st = api->GetTensorShapeElementCount(info, &count);
        api->ReleaseTensorTypeAndShapeInfo(info);
        if (st) { release_status(api, st); rc = -5; break; }
        st = api->GetTensorMutableData(outputs[i], (void **)&data);
        if (st || !data) { release_status(api, st); rc = -6; break; }
        if (count > out_caps[i]) { rc = -7; break; }
        memcpy(out_ptrs[i], data, count * sizeof(float));
        out_lens[i] = count;
    }

    for (size_t i = 0; i < r->num_outputs; i++) {
        if (outputs[i]) api->ReleaseValue(outputs[i]);
    }
    return rc;
}

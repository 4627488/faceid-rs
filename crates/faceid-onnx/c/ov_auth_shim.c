/* OpenVINO 2026 C ABI shim for Intel NPU-accelerated Face ID Auth:
 *   - SCRFD detector    ([1,3,640,640] -> 9 outputs) Face Detection (~2.1 ms on NPU)
 *   - w600k_mbf.onnx    ([1,3,112,112] -> [1,512])   MobileFaceNet ArcFace (~2.7 ms on NPU)
 *   - w600k_r50.onnx    ([1,3,112,112] -> [1,512])   ArcFace ResNet50 (~9.9 ms on NPU)
 *   - 2d106det.onnx     ([1,3,192,192] -> [1,212])   106-pt Eye/Attention (~1.4 ms on NPU)
 *   - minifasnet_v2.onnx([1,3,80,80]   -> [1,3])     RGB Anti-Spoofing (~1.1 ms on NPU)
 */
#include <openvino/c/openvino.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>

/* Process-wide refcounted ov_core_t so all loaded models share a single Level Zero / NPU
 * context while active, and still free 100% of OpenVINO memory on idle unload.
 */
static pthread_mutex_t g_core_mu = PTHREAD_MUTEX_INITIALIZER;
static ov_core_t *g_core = NULL;
static size_t g_core_refs = 0;

static ov_core_t *acquire_shared_core(void) {
    pthread_mutex_lock(&g_core_mu);
    if (!g_core) {
        if (ov_core_create(&g_core) != OK) {
            g_core = NULL;
            pthread_mutex_unlock(&g_core_mu);
            return NULL;
        }
    }
    g_core_refs++;
    ov_core_t *c = g_core;
    pthread_mutex_unlock(&g_core_mu);
    return c;
}

static void release_shared_core(void) {
    pthread_mutex_lock(&g_core_mu);
    if (g_core_refs > 0) {
        g_core_refs--;
        if (g_core_refs == 0 && g_core) {
            ov_core_free(g_core);
            g_core = NULL;
        }
    }
    pthread_mutex_unlock(&g_core_mu);
}

static ov_status_e compile_with_props(
    ov_core_t *core,
    const ov_model_t *model,
    const char *device,
    const char *cache_dir,
    ov_compiled_model_t **out_compiled
) {
    ov_property_t props[2];
    size_t nprops = 0;
    if (cache_dir && cache_dir[0] != '\0') {
        props[nprops].key = ov_property_key_cache_dir;
        props[nprops].value = cache_dir;
        nprops++;
    }
    props[nprops].key = ov_property_key_hint_performance_mode;
    props[nprops].value = "LATENCY";
    nprops++;

    ov_status_e st = ov_core_compile_model_props(core, model, device, nprops, props, out_compiled);
    if (st != OK && cache_dir && cache_dir[0] != '\0') {
        /* Retry without CACHE_DIR in case cache directory is read-only under sandbox */
        ov_property_t p = { ov_property_key_hint_performance_mode, "LATENCY" };
        st = ov_core_compile_model_props(core, model, device, 1, &p, out_compiled);
    }
    return st;
}

typedef struct {
    ov_compiled_model_t *compiled;
    ov_infer_request_t *req;
    int in_h;
    int in_w;
    size_t out_len;
    int using_npu;
} OvSingle;

typedef struct {
    ov_core_t *core;
    OvSingle rec;
    OvSingle lmk;
    OvSingle fas;
} OvAuthEngine;

static int init_single(
    ov_core_t *core,
    const char *path,
    int h,
    int w,
    size_t out_len,
    const char *cache_dir,
    OvSingle *out
) {
    ov_model_t *model = NULL;
    if (ov_core_read_model(core, path, NULL, &model) != OK || !model) return -1;

    ov_dimension_t dims[4] = {{1, 1}, {3, 3}, {h, h}, {w, w}};
    ov_partial_shape_t ps = {{4, 4}, dims};
    if (ov_model_reshape_single_input(model, ps) != OK) {
        ov_model_free(model);
        return -2;
    }

    ov_status_e st = compile_with_props(core, model, "NPU", cache_dir, &out->compiled);
    if (st == OK && out->compiled) {
        out->using_npu = 1;
    } else {
        fprintf(stderr, "faceid-authd: NPU compile failed for %s (%s), fallback CPU\n", path, ov_get_last_err_msg());
        st = compile_with_props(core, model, "CPU", cache_dir, &out->compiled);
        if (st != OK || !out->compiled) {
            ov_model_free(model);
            return -3;
        }
        out->using_npu = 0;
    }
    ov_model_free(model);

    if (ov_compiled_model_create_infer_request(out->compiled, &out->req) != OK || !out->req)
        return -4;

    out->in_h = h;
    out->in_w = w;
    out->out_len = out_len;
    return 0;
}

static void free_single(OvSingle *s) {
    if (s->req) ov_infer_request_free(s->req);
    if (s->compiled) ov_compiled_model_free(s->compiled);
    memset(s, 0, sizeof(*s));
}

static int run_single(OvSingle *s, float *in_nchw, float *out_buf) {
    int64_t dims[4] = {1, 3, s->in_h, s->in_w};
    ov_shape_t shape;
    if (ov_shape_create(4, dims, &shape) != OK) return -1;

    ov_tensor_t *in_t = NULL;
    ov_status_e st = ov_tensor_create_from_host_ptr(F32, shape, (void *)in_nchw, &in_t);
    ov_shape_free(&shape);
    if (st != OK || !in_t) return -2;

    st = ov_infer_request_set_input_tensor_by_index(s->req, 0, in_t);
    ov_tensor_free(in_t);
    if (st != OK) return -3;

    if (ov_infer_request_infer(s->req) != OK) return -4;

    ov_tensor_t *out_t = NULL;
    if (ov_infer_request_get_output_tensor_by_index(s->req, 0, &out_t) != OK || !out_t)
        return -5;

    size_t sz = 0;
    void *data = NULL;
    int rc = -6;
    if (ov_tensor_get_size(out_t, &sz) == OK && sz >= s->out_len &&
        ov_tensor_data(out_t, &data) == OK && data) {
        memcpy(out_buf, data, s->out_len * sizeof(float));
        rc = 0;
    }
    ov_tensor_free(out_t);
    return rc;
}

OvAuthEngine *ov_auth_create(
    const char *rec_path,
    const char *lmk_path,
    const char *fas_path,
    const char *cache_dir
) {
    OvAuthEngine *e = (OvAuthEngine *)calloc(1, sizeof(OvAuthEngine));
    if (!e) return NULL;

    e->core = acquire_shared_core();
    if (!e->core) goto fail;

    if (init_single(e->core, rec_path, 112, 112, 512, cache_dir, &e->rec) != 0) goto fail;
    if (init_single(e->core, lmk_path, 192, 192, 212, cache_dir, &e->lmk) != 0) goto fail;
    if (init_single(e->core, fas_path, 80, 80, 3, cache_dir, &e->fas) != 0) goto fail;
    return e;

fail:
    free_single(&e->fas);
    free_single(&e->lmk);
    free_single(&e->rec);
    if (e->core) release_shared_core();
    free(e);
    return NULL;
}

int ov_auth_is_npu(const OvAuthEngine *e) {
    return (e && e->rec.using_npu && e->lmk.using_npu && e->fas.using_npu) ? 1 : 0;
}

int ov_auth_run_rec(OvAuthEngine *e, float *in_nchw, float *out_512) {
    return e ? run_single(&e->rec, in_nchw, out_512) : -1;
}

int ov_auth_run_lmk(OvAuthEngine *e, float *in_nchw, float *out_212) {
    return e ? run_single(&e->lmk, in_nchw, out_212) : -1;
}

int ov_auth_run_fas(OvAuthEngine *e, float *in_nchw, float *out_3) {
    return e ? run_single(&e->fas, in_nchw, out_3) : -1;
}

void ov_auth_destroy(OvAuthEngine *e) {
    if (!e) return;
    free_single(&e->fas);
    free_single(&e->lmk);
    free_single(&e->rec);
    if (e->core) release_shared_core();
    free(e);
}

/* Generic multi-output Intel NPU runner for SCRFD (9 outputs) and ArcFace (1 output).
 * Compiles strictly on "NPU" and returns NULL if NPU is unavailable so caller can fall
 * back cleanly to ONNX Runtime CPU.
 */
typedef struct {
    ov_compiled_model_t *compiled;
    ov_infer_request_t *req;
    size_t num_outputs;
} OvNpuRunner;

OvNpuRunner *ov_npu_runner_create(
    const char *model_path,
    const int64_t *input_shape,
    size_t input_rank,
    const char *cache_dir
) {
    if (!model_path || !input_shape || input_rank == 0) return NULL;
    ov_core_t *core = acquire_shared_core();
    if (!core) return NULL;

    ov_model_t *model = NULL;
    if (ov_core_read_model(core, model_path, NULL, &model) != OK || !model) {
        release_shared_core();
        return NULL;
    }

    ov_partial_shape_t pshape = {0};
    if (ov_partial_shape_create_static((int64_t)input_rank, input_shape, &pshape) != OK) {
        ov_model_free(model);
        release_shared_core();
        return NULL;
    }
    ov_status_e rst = ov_model_reshape_single_input(model, pshape);
    ov_partial_shape_free(&pshape);
    if (rst != OK) {
        ov_model_free(model);
        release_shared_core();
        return NULL;
    }

    ov_compiled_model_t *compiled = NULL;
    ov_status_e st = compile_with_props(core, model, "NPU", cache_dir, &compiled);
    ov_model_free(model);
    if (st != OK || !compiled) {
        fprintf(stderr, "faceid-authd: NPU compile skipped for %s (%s), using ORT CPU\n",
                model_path, ov_get_last_err_msg());
        release_shared_core();
        return NULL;
    }

    OvNpuRunner *r = (OvNpuRunner *)calloc(1, sizeof(OvNpuRunner));
    if (!r) {
        ov_compiled_model_free(compiled);
        release_shared_core();
        return NULL;
    }
    r->compiled = compiled;
    if (ov_compiled_model_outputs_size(compiled, &r->num_outputs) != OK ||
        r->num_outputs == 0 || r->num_outputs > 16) {
        ov_compiled_model_free(compiled);
        free(r);
        release_shared_core();
        return NULL;
    }
    if (ov_compiled_model_create_infer_request(compiled, &r->req) != OK || !r->req) {
        ov_compiled_model_free(compiled);
        free(r);
        release_shared_core();
        return NULL;
    }
    return r;
}

size_t ov_npu_runner_num_outputs(const OvNpuRunner *r) {
    return r ? r->num_outputs : 0;
}

int ov_npu_runner_run_f32(
    OvNpuRunner *r,
    const float *input_data,
    const int64_t *input_shape,
    size_t input_rank,
    float **out_ptrs,
    const size_t *out_caps,
    size_t *out_lens,
    size_t max_outputs
) {
    if (!r || !input_data || !input_shape || max_outputs < r->num_outputs) return -1;

    ov_shape_t shape = {0};
    if (ov_shape_create((int64_t)input_rank, input_shape, &shape) != OK) return -2;

    ov_tensor_t *in_t = NULL;
    ov_status_e st = ov_tensor_create_from_host_ptr(F32, shape, (void *)input_data, &in_t);
    ov_shape_free(&shape);
    if (st != OK || !in_t) return -3;

    st = ov_infer_request_set_input_tensor_by_index(r->req, 0, in_t);
    ov_tensor_free(in_t);
    if (st != OK) return -4;

    if (ov_infer_request_infer(r->req) != OK) return -5;

    for (size_t i = 0; i < r->num_outputs; i++) {
        ov_tensor_t *out_t = NULL;
        size_t count = 0;
        void *data = NULL;
        if (ov_infer_request_get_output_tensor_by_index(r->req, i, &out_t) != OK || !out_t) {
            return -6;
        }
        if (ov_tensor_get_size(out_t, &count) != OK ||
            ov_tensor_data(out_t, &data) != OK || !data) {
            ov_tensor_free(out_t);
            return -7;
        }
        if (count > out_caps[i]) {
            ov_tensor_free(out_t);
            return -8;
        }
        memcpy(out_ptrs[i], data, count * sizeof(float));
        out_lens[i] = count;
        ov_tensor_free(out_t);
    }
    return 0;
}

void ov_npu_runner_destroy(OvNpuRunner *r) {
    if (!r) return;
    if (r->req) ov_infer_request_free(r->req);
    if (r->compiled) ov_compiled_model_free(r->compiled);
    free(r);
    release_shared_core();
}

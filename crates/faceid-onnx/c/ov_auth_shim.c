/* OpenVINO 2026 C ABI shim for Intel NPU-accelerated Face ID Auth:
 *   - w600k_r50.onnx    ([1,3,112,112] -> [1,512])  ArcFace ResNet50 (~9.9 ms on NPU)
 *   - 2d106det.onnx     ([1,3,192,192] -> [1,212])  106-pt Eye/Attention (~1.4 ms on NPU)
 *   - minifasnet_v2.onnx([1,3,80,80]   -> [1,3])    RGB Anti-Spoofing (~1.1 ms on NPU)
 */
#include <openvino/c/openvino.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>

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

static int init_single(ov_core_t *core, const char *path, int h, int w, size_t out_len, OvSingle *out) {
    ov_model_t *model = NULL;
    if (ov_core_read_model(core, path, NULL, &model) != OK || !model) return -1;

    ov_dimension_t dims[4] = {{1, 1}, {3, 3}, {h, h}, {w, w}};
    ov_partial_shape_t ps = {{4, 4}, dims};
    if (ov_model_reshape_single_input(model, ps) != OK) {
        ov_model_free(model);
        return -2;
    }

    ov_status_e st = ov_core_compile_model(core, model, "NPU", 0, &out->compiled);
    if (st == OK && out->compiled) {
        out->using_npu = 1;
    } else {
        fprintf(stderr, "faceid-authd: NPU compile failed for %s (%s), fallback CPU\n", path, ov_get_last_err_msg());
        st = ov_core_compile_model(core, model, "CPU", 0, &out->compiled);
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

    if (ov_core_create(&e->core) != OK) goto fail;
    if (cache_dir && cache_dir[0] != '\0') {
        (void)ov_core_set_property(e->core, "NPU", "CACHE_DIR", cache_dir);
        (void)ov_core_set_property(e->core, "CPU", "CACHE_DIR", cache_dir);
    }

    if (init_single(e->core, rec_path, 112, 112, 512, &e->rec) != 0) goto fail;
    if (init_single(e->core, lmk_path, 192, 192, 212, &e->lmk) != 0) goto fail;
    if (init_single(e->core, fas_path, 80, 80, 3, &e->fas) != 0) goto fail;
    return e;

fail:
    free_single(&e->fas);
    free_single(&e->lmk);
    free_single(&e->rec);
    if (e->core) ov_core_free(e->core);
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
    if (e->core) ov_core_free(e->core);
    free(e);
}

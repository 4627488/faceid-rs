//! Lightweight zero-dependency internationalization (i18n) for `faceid-panel`.
//! Automatically detects `FACEID_LANG`, `LC_ALL`, `LC_MESSAGES`, and `LANG`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    ZhHans,
    ZhHant,
}

pub struct Strings {
    pub app_title: &'static str,
    pub refresh_tooltip: &'static str,
    pub tab_overview: &'static str,
    pub tab_wizard: &'static str,

    pub grp_status_title: &'static str,
    pub grp_status_desc: &'static str,
    pub row_daemon_title: &'static str,
    pub row_npu_title: &'static str,
    pub row_vault_title: &'static str,
    pub checking: &'static str,

    pub npu_active: &'static str,
    pub npu_no_models: &'static str,
    pub npu_cpu_fallback: &'static str,
    pub daemon_fmt_service: &'static str,
    pub daemon_fmt_socket: &'static str,
    pub vault_tpm_sealed: &'static str,
    pub vault_host_key: &'static str,
    pub vault_user: &'static str,
    pub vault_enrolled: &'static str,
    pub vault_not_enrolled: &'static str,

    pub grp_bio_title: &'static str,
    pub row_enroll_title: &'static str,
    pub row_enroll_sub: &'static str,
    pub btn_enroll: &'static str,
    pub row_test_title: &'static str,
    pub row_test_sub: &'static str,
    pub btn_test: &'static str,
    pub row_probe_title: &'static str,
    pub row_probe_sub: &'static str,
    pub btn_probe: &'static str,

    pub grp_maint_title: &'static str,
    pub row_restart_title: &'static str,
    pub row_restart_sub: &'static str,
    pub btn_restart: &'static str,
    pub row_revoke_title: &'static str,
    pub row_revoke_sub: &'static str,
    pub btn_revoke: &'static str,

    // Setup & Model Wizard tab
    pub grp_models_title: &'static str,
    pub grp_models_desc: &'static str,
    pub row_model_status_title: &'static str,
    pub row_det_title: &'static str,
    pub row_det_sub: &'static str,
    pub row_rec_title: &'static str,
    pub row_rec_sub: &'static str,
    pub row_att_title: &'static str,
    pub row_att_sub: &'static str,
    pub row_liv_title: &'static str,
    pub row_liv_sub: &'static str,
    pub row_apply_title: &'static str,
    pub row_apply_sub: &'static str,
    pub btn_apply_models: &'static str,
    pub row_list_models_title: &'static str,
    pub row_list_models_sub: &'static str,
    pub btn_list_models: &'static str,

    pub grp_steps_title: &'static str,
    pub grp_steps_desc: &'static str,
    pub row_step1_title: &'static str,
    pub row_step1_sub: &'static str,
    pub btn_step1: &'static str,
    pub row_step2_title: &'static str,
    pub row_step2_sub: &'static str,
    pub btn_step2: &'static str,
    pub row_step3_title: &'static str,
    pub row_step3_sub: &'static str,
    pub btn_step3: &'static str,

    pub models_ready_fmt: &'static str,
    pub models_missing_fmt: &'static str,

    pub log_ready: &'static str,

    pub act_enroll: &'static str,
    pub act_test: &'static str,
    pub act_probe: &'static str,
    pub act_detect: &'static str,
    pub act_apply_models: &'static str,
    pub act_list_models: &'static str,
    pub act_restart: &'static str,
    pub act_revoke: &'static str,
    pub toast_ok_suffix: &'static str,
    pub toast_fail_suffix: &'static str,
    pub toast_launch_err: &'static str,
}

const EN: Strings = Strings {
    app_title: "Face ID",
    refresh_tooltip: "Refresh Status",
    tab_overview: "Overview",
    tab_wizard: "Setup & Models",

    grp_status_title: "Hardware &amp; Security Status",
    grp_status_desc: "5-Layer Protection: Active IR + Simultaneous RGB + ResNet50 NPU + Attention-Aware + MiniFASNetV2 + TPM 2.0 BioHash",
    row_daemon_title: "Authentication Daemon",
    row_npu_title: "Intel NPU 5-Layer Engine",
    row_vault_title: "TPM 2.0 BioHash Vault",
    checking: "Checking...",

    npu_active: "Active — ResNet50 ArcFace + 2d106det Attention + MiniFASNetV2",
    npu_no_models: "Intel NPU detected — optional 5-layer ONNX models not installed",
    npu_cpu_fallback: "CPU fallback — SCRFD + MobileFaceNet ArcFace",
    daemon_fmt_service: "service",
    daemon_fmt_socket: "socket",
    vault_tpm_sealed: "Sealed (systemd-creds)",
    vault_host_key: "Host Key",
    vault_user: "User",
    vault_enrolled: "Enrolled (BioHash)",
    vault_not_enrolled: "Not enrolled",

    grp_bio_title: "Biometric Enrollment &amp; Verification",
    row_enroll_title: "Enroll Face (IR + RGB Simultaneous)",
    row_enroll_sub: "Capture synchronized IR &amp; RGB anchors in one pass and seal to TPM 2.0",
    btn_enroll: "Enroll Face",
    row_test_title: "Test Live Unlock",
    row_test_sub: "Verify full 5-layer NPU recognition, EAR attention, and MiniFASNetV2 liveness",
    btn_test: "Run Test",
    row_probe_title: "Probe NPU &amp; Sensors",
    row_probe_sub: "Inspect live Eye Aspect Ratio (EAR), head yaw, and anti-spoofing score",
    btn_probe: "Probe",

    grp_maint_title: "Daemon &amp; Maintenance",
    row_restart_title: "Restart Face ID Daemon",
    row_restart_sub: "Reload NPU models and systemd socket listener",
    btn_restart: "Restart",
    row_revoke_title: "Revoke All BioHash Templates",
    row_revoke_sub: "Permanently shred &amp; delete TPM-sealed templates for current user",
    btn_revoke: "Revoke",

    grp_models_title: "Model Candidates &amp; Downloader",
    grp_models_desc: "Select models for each pipeline stage. Missing ONNX files are downloaded automatically to /usr/local/share/faceid-models.",
    row_model_status_title: "Selected Models Status",
    row_det_title: "Face Detector (SCRFD)",
    row_det_sub: "Locates face bounding box &amp; 5 alignment keypoints",
    row_rec_title: "Identity Recognizer (ArcFace 512D)",
    row_rec_sub: "Switching recognizer backbone requires re-enrolling your face",
    row_att_title: "Attention-Aware Gate (106-pt)",
    row_att_sub: "Blocks unlock when eyes are closed or looking away",
    row_liv_title: "RGB Anti-Spoofing (MiniFASNetV2)",
    row_liv_sub: "Rejects screens, photos, and mask seams on RGB frames",
    row_apply_title: "Save Selection &amp; Download Missing",
    row_apply_sub: "Downloads any missing selected models, writes config.toml, and reloads daemon",
    btn_apply_models: "Apply & Download",
    row_list_models_title: "Inspect Local Models",
    row_list_models_sub: "Show installed status and file sizes in /usr/local/share/faceid-models",
    btn_list_models: "List Models",

    grp_steps_title: "Guided Setup Checklist",
    grp_steps_desc: "Follow these 3 steps on a new machine to finish setup.",
    row_step1_title: "Step 1 · Detect Hardware",
    row_step1_sub: "Verify IR/RGB cameras, Intel NPU, and TPM 2.0 availability",
    btn_step1: "Detect",
    row_step2_title: "Step 2 · Simultaneous Face Enrollment",
    row_step2_sub: "Capture IR + RGB anchors together and seal into TPM 2.0",
    btn_step2: "Enroll Now",
    row_step3_title: "Step 3 · Verify Live Unlock",
    row_step3_sub: "Confirm 5-layer verification passes before enabling PAM lockscreen",
    btn_step3: "Verify",

    models_ready_fmt: "All selected models installed",
    models_missing_fmt: "Missing",

    log_ready: "Ready. Select an action above or switch to Setup & Models to configure and download ONNX models.\n",

    act_enroll: "Enroll Face (IR + RGB)",
    act_test: "Live Security Test",
    act_probe: "Probe NPU & Sensors",
    act_detect: "Hardware Detection",
    act_apply_models: "Apply & Download Models",
    act_list_models: "List Installed Models",
    act_restart: "Restart Face ID Daemon",
    act_revoke: "Revoke BioHash Templates",
    toast_ok_suffix: "succeeded",
    toast_fail_suffix: "failed or cancelled",
    toast_launch_err: "launch error",
};

const ZH_HANS: Strings = Strings {
    app_title: "面容识别",
    refresh_tooltip: "刷新状态",
    tab_overview: "概览",
    tab_wizard: "安装向导与模型",

    grp_status_title: "硬件与安全状态",
    grp_status_desc: "五层防护：主动红外 + 同步 RGB + ResNet50 NPU + 注视感知 + MiniFASNetV2 活体防伪 + TPM 2.0 BioHash",
    row_daemon_title: "认证守护进程",
    row_npu_title: "Intel NPU 五层引擎",
    row_vault_title: "TPM 2.0 生物保险库",
    checking: "检测中...",

    npu_active: "已启用 — ResNet50 ArcFace + 2d106det 注视感知 + MiniFASNetV2 活体",
    npu_no_models: "已检测到 Intel NPU — 尚未安装可选五层 ONNX 模型",
    npu_cpu_fallback: "CPU 回退模式 — SCRFD + MobileFaceNet ArcFace",
    daemon_fmt_service: "服务",
    daemon_fmt_socket: "套接字",
    vault_tpm_sealed: "硬件密封 (systemd-creds)",
    vault_host_key: "主机密钥",
    vault_user: "用户",
    vault_enrolled: "已录入 (BioHash)",
    vault_not_enrolled: "未录入",

    grp_bio_title: "面容录入与安全验证",
    row_enroll_title: "录入面容（红外 + RGB 同步）",
    row_enroll_sub: "一次同步采集红外与 RGB 锚点并密封存入 TPM 2.0",
    btn_enroll: "录入面容",
    row_test_title: "实时解锁测试",
    row_test_sub: "完整验证五层 NPU 识别、睁眼注视感知与 MiniFASNetV2 活体检测",
    btn_test: "开始测试",
    row_probe_title: "检测 NPU 与传感器",
    row_probe_sub: "实时查看眼部开合度 (EAR)、头部偏航角与防伪活体分数",
    btn_probe: "实时检测",

    grp_maint_title: "守护进程与维护",
    row_restart_title: "重启面容守护进程",
    row_restart_sub: "重新加载 NPU 模型与 systemd 套接字监听",
    btn_restart: "重启服务",
    row_revoke_title: "吊销全部生物模板",
    row_revoke_sub: "永久粉碎并删除当前用户的 TPM 密封 BioHash 模板",
    btn_revoke: "吊销模板",

    grp_models_title: "模型候选切换与下载",
    grp_models_desc: "为每个识别阶段选择候选模型。缺失的 ONNX 模型会自动下载至 /usr/local/share/faceid-models。",
    row_model_status_title: "当前所选模型状态",
    row_det_title: "人脸检测模型 (SCRFD)",
    row_det_sub: "定位人脸框与 5 点对齐关键点",
    row_rec_title: "身份识别骨干网络 (ArcFace 512D)",
    row_rec_sub: "切换识别骨干网络后需要重新录入面容",
    row_att_title: "注视感知与睁眼检测 (106 点)",
    row_att_sub: "闭眼、睡眠或未直视屏幕时拒绝解锁",
    row_liv_title: "RGB 纹理活体防伪 (MiniFASNetV2)",
    row_liv_sub: "在 RGB 帧上拦截屏幕翻拍、照片与假体接缝",
    row_apply_title: "保存模型配置并下载缺失模型",
    row_apply_sub: "自动下载缺失模型、写入 config.toml 并热重载守护进程",
    btn_apply_models: "应用并下载",
    row_list_models_title: "查看本地已安装模型",
    row_list_models_sub: "检查 /usr/local/share/faceid-models 中各候选模型的状态与体积",
    btn_list_models: "查看模型",

    grp_steps_title: "新手快速安装向导",
    grp_steps_desc: "在新设备上按以下 3 步即可完成全部初始化。",
    row_step1_title: "第 1 步 · 探测硬件环境",
    row_step1_sub: "检查红外 / RGB 摄像头、Intel NPU 与 TPM 2.0 就绪状态",
    btn_step1: "探测硬件",
    row_step2_title: "第 2 步 · 红外 + RGB 同步录入",
    row_step2_sub: "一次同步采集双摄面容并加密写入 TPM 2.0",
    btn_step2: "立即录入",
    row_step3_title: "第 3 步 · 验证五层解锁",
    row_step3_sub: "确认识别与活体检测全部通过",
    btn_step3: "开始验证",

    models_ready_fmt: "所选模型已全部就绪",
    models_missing_fmt: "缺少模型",

    log_ready: "就绪。点击上方操作或切换到「安装向导与模型」管理候选模型与下载。\n",

    act_enroll: "录入面容（红外 + RGB）",
    act_test: "实时安全测试",
    act_probe: "检测 NPU 与传感器",
    act_detect: "硬件探测",
    act_apply_models: "应用并下载模型",
    act_list_models: "查看本地模型",
    act_restart: "重启面容守护进程",
    act_revoke: "吊销生物模板",
    toast_ok_suffix: "已完成",
    toast_fail_suffix: "失败或已取消",
    toast_launch_err: "启动失败",
};

const ZH_HANT: Strings = Strings {
    app_title: "面容辨識",
    refresh_tooltip: "重新整理狀態",
    tab_overview: "概覽",
    tab_wizard: "安裝精靈與模型",

    grp_status_title: "硬體與安全狀態",
    grp_status_desc: "五層防護：主動紅外 + 同步 RGB + ResNet50 NPU + 注視感知 + MiniFASNetV2 活體防偽 + TPM 2.0 BioHash",
    row_daemon_title: "認證守護程序",
    row_npu_title: "Intel NPU 五層引擎",
    row_vault_title: "TPM 2.0 生物保險庫",
    checking: "偵測中...",

    npu_active: "已啟用 — ResNet50 ArcFace + 2d106det 注視感知 + MiniFASNetV2 活體",
    npu_no_models: "已偵測到 Intel NPU — 尚未安裝可選五層 ONNX 模型",
    npu_cpu_fallback: "CPU 回退模式 — SCRFD + MobileFaceNet ArcFace",
    daemon_fmt_service: "服務",
    daemon_fmt_socket: "通訊端",
    vault_tpm_sealed: "硬體密封 (systemd-creds)",
    vault_host_key: "主機金鑰",
    vault_user: "使用者",
    vault_enrolled: "已登錄 (BioHash)",
    vault_not_enrolled: "未登錄",

    grp_bio_title: "面容登錄與安全驗證",
    row_enroll_title: "登錄面容（紅外 + RGB 同步）",
    row_enroll_sub: "一次同步擷取紅外與 RGB 錨點並密封存入 TPM 2.0",
    btn_enroll: "登錄面容",
    row_test_title: "即時解鎖測試",
    row_test_sub: "完整驗證五層 NPU 辨識、睜眼注視感知與 MiniFASNetV2 活體偵測",
    btn_test: "開始測試",
    row_probe_title: "偵測 NPU 與感測器",
    row_probe_sub: "即時檢視眼部開合度 (EAR)、頭部偏航角與防偽活體分數",
    btn_probe: "即時偵測",

    grp_maint_title: "守護程序與維護",
    row_restart_title: "重新啟動面容守護程序",
    row_restart_sub: "重新載入 NPU 模型與 systemd 通訊端監聽",
    btn_restart: "重新啟動",
    row_revoke_title: "撤銷全部生物範本",
    row_revoke_sub: "永久粉碎並刪除目前使用者的 TPM 密封 BioHash 範本",
    btn_revoke: "撤銷範本",

    grp_models_title: "模型候選切換與下載",
    grp_models_desc: "為每個辨識階段選擇候選模型。缺少的 ONNX 模型會自動下載至 /usr/local/share/faceid-models。",
    row_model_status_title: "目前所選模型狀態",
    row_det_title: "人臉偵測模型 (SCRFD)",
    row_det_sub: "定位人臉框與 5 點對齊關鍵點",
    row_rec_title: "身分辨識骨幹網路 (ArcFace 512D)",
    row_rec_sub: "切換辨識骨幹網路後需重新登錄面容",
    row_att_title: "注視感知與睜眼偵測 (106 點)",
    row_att_sub: "閉眼、睡眠或未直視螢幕時拒絕解鎖",
    row_liv_title: "RGB 紋理活體防偽 (MiniFASNetV2)",
    row_liv_sub: "在 RGB 幀上攔截螢幕翻拍、照片與假體接縫",
    row_apply_title: "儲存模型設定並下載缺失模型",
    row_apply_sub: "自動下載缺失模型、寫入 config.toml 並重載守護程序",
    btn_apply_models: "套用並下載",
    row_list_models_title: "檢視本機已安裝模型",
    row_list_models_sub: "檢查 /usr/local/share/faceid-models 中各候選模型的狀態與大小",
    btn_list_models: "檢視模型",

    grp_steps_title: "新手快速安裝精靈",
    grp_steps_desc: "在新裝置上依以下 3 步驟即可完成初始化。",
    row_step1_title: "步驟 1 · 偵測硬體環境",
    row_step1_sub: "檢查紅外 / RGB 攝影機、Intel NPU 與 TPM 2.0 就緒狀態",
    btn_step1: "偵測硬體",
    row_step2_title: "步驟 2 · 紅外 + RGB 同步登錄",
    row_step2_sub: "一次同步擷取雙攝面容並加密寫入 TPM 2.0",
    btn_step2: "立即登錄",
    row_step3_title: "步驟 3 · 驗證五層解鎖",
    row_step3_sub: "確認辨識與活體偵測全部通過",
    btn_step3: "開始驗證",

    models_ready_fmt: "所選模型已全部就緒",
    models_missing_fmt: "缺少模型",

    log_ready: "就緒。請點選上方操作或切換至「安裝精靈與模型」管理候選模型與下載。\n",

    act_enroll: "登錄面容（紅外 + RGB）",
    act_test: "即時安全測試",
    act_probe: "偵測 NPU 與感測器",
    act_detect: "硬體偵測",
    act_apply_models: "套用並下載模型",
    act_list_models: "檢視本機模型",
    act_restart: "重新啟動面容守護程序",
    act_revoke: "撤銷生物範本",
    toast_ok_suffix: "已完成",
    toast_fail_suffix: "失敗或已取消",
    toast_launch_err: "啟動失敗",
};

pub fn detect_lang() -> Lang {
    let raw = std::env::var("FACEID_LANG")
        .or_else(|_| std::env::var("LC_ALL"))
        .or_else(|_| std::env::var("LC_MESSAGES"))
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_default()
        .to_ascii_lowercase();

    if raw.starts_with("zh_tw")
        || raw.starts_with("zh-tw")
        || raw.starts_with("zh_hk")
        || raw.starts_with("zh-hk")
        || raw.starts_with("zh_mo")
        || raw.contains("hant")
    {
        Lang::ZhHant
    } else if raw.starts_with("zh") {
        Lang::ZhHans
    } else {
        Lang::En
    }
}

pub fn tr() -> &'static Strings {
    match detect_lang() {
        Lang::En => &EN,
        Lang::ZhHans => &ZH_HANS,
        Lang::ZhHant => &ZH_HANT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_non_empty() {
        for s in [&EN, &ZH_HANS, &ZH_HANT] {
            assert!(!s.app_title.is_empty());
            assert!(!s.btn_enroll.is_empty());
            assert!(!s.btn_apply_models.is_empty());
            assert!(!s.log_ready.is_empty());
        }
    }
}

//! Lightweight zero-dependency internationalization (i18n) for `faceid-panel`.
//! Priority: `~/.config/faceid-panel/lang` > `FACEID_LANG` > `LC_ALL` > `LC_MESSAGES` > `LANGUAGE` > `LANG`.

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    ZhHans,
    ZhHant,
}

pub struct Strings {
    pub app_title: &'static str,
    pub refresh_tooltip: &'static str,
    pub tab_faces: &'static str,
    pub tab_history: &'static str,
    pub tab_settings: &'static str,

    // Tab 1: Faces & Live Preview
    pub grp_status_title: &'static str,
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

    pub grp_preview_title: &'static str,
    pub grp_preview_desc: &'static str,
    pub preview_idle_hint: &'static str,
    pub preview_enrolling_hint: &'static str,
    pub pose_front: &'static str,
    pub pose_left: &'static str,
    pub pose_right: &'static str,
    pub pose_up: &'static str,
    pub pose_down: &'static str,
    pub pose_rotate_prefix: &'static str,
    pub btn_enroll: &'static str,
    pub btn_test: &'static str,
    pub btn_probe: &'static str,

    pub grp_enrolled_title: &'static str,
    pub grp_enrolled_desc: &'static str,
    pub face_primary_title: &'static str,
    pub face_alt_prefix: &'static str,
    pub face_angles_unit: &'static str,
    pub adaptive_bank_title: &'static str,
    pub adaptive_samples_unit: &'static str,
    pub btn_reset_adaptive: &'static str,
    pub enrolled_at_prefix: &'static str,
    pub dual_sensor_tag: &'static str,
    pub single_sensor_tag: &'static str,
    pub btn_delete: &'static str,
    pub empty_faces_title: &'static str,
    pub empty_faces_sub: &'static str,
    pub row_revoke_title: &'static str,
    pub row_revoke_sub: &'static str,
    pub btn_revoke: &'static str,

    // Tab 2: Unlock History
    pub grp_history_title: &'static str,
    pub grp_history_desc: &'static str,
    pub row_clear_hist_title: &'static str,
    pub row_clear_hist_sub: &'static str,
    pub btn_clear_hist: &'static str,
    pub empty_hist_title: &'static str,
    pub empty_hist_sub: &'static str,
    pub hist_ok: &'static str,
    pub hist_fail: &'static str,
    pub hist_learned: &'static str,
    pub mode_5layer: &'static str,
    pub mode_dark_ir: &'static str,
    pub mode_ir_only: &'static str,
    pub mode_rgb_only: &'static str,
    pub mode_nomatch: &'static str,

    // Tab 3: Models & Settings
    pub grp_pref_title: &'static str,
    pub row_lang_title: &'static str,
    pub row_lang_sub: &'static str,
    pub btn_save_lang: &'static str,
    pub toast_lang_saved: &'static str,
    pub row_thresh_title: &'static str,
    pub row_restart_title: &'static str,
    pub row_restart_sub: &'static str,
    pub btn_restart: &'static str,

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
    pub row_detect_title: &'static str,
    pub row_detect_sub: &'static str,
    pub btn_detect: &'static str,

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
    pub act_delete_face: &'static str,
    pub act_clear_hist: &'static str,
    pub toast_ok_suffix: &'static str,
    pub toast_fail_suffix: &'static str,
    pub toast_launch_err: &'static str,
}

const EN: Strings = Strings {
    app_title: "Face ID",
    refresh_tooltip: "Refresh",
    tab_faces: "Faces",
    tab_history: "Unlock History",
    tab_settings: "Models & Settings",

    grp_status_title: "Security Status",
    row_daemon_title: "Authentication Daemon",
    row_npu_title: "Intel NPU 5-Layer Engine",
    row_vault_title: "TPM 2.0 BioHash Vault",
    checking: "Checking...",

    npu_active: "Active — ResNet50 ArcFace + 2d106det Attention + MiniFASNetV2",
    npu_no_models: "Intel NPU detected — optional 5-layer ONNX models not installed",
    npu_cpu_fallback: "CPU fallback — SCRFD + MobileFaceNet ArcFace",
    daemon_fmt_service: "service",
    daemon_fmt_socket: "socket",
    vault_tpm_sealed: "TPM 2.0 Sealed",
    vault_host_key: "Host Key",
    vault_user: "User",
    vault_enrolled: "Enrolled",
    vault_not_enrolled: "Not enrolled",

    grp_preview_title: "Live Dual-Camera Enrollment",
    grp_preview_desc: "Left: RGB Camera · Right: 850nm IR Camera (106-pt Yellow Landmark Dots)",
    preview_idle_hint: "Click 'Enroll New Face' and slowly rotate your head until coverage reaches 100%",
    preview_enrolling_hint: "Starting dual-camera live preview...",
    pose_front: "Center",
    pose_left: "Left",
    pose_right: "Right",
    pose_up: "Up",
    pose_down: "Down",
    pose_rotate_prefix: "Slowly rotate head",
    btn_enroll: "Enroll New Face",
    btn_test: "Test Live Unlock",
    btn_probe: "Probe Sensors",

    grp_enrolled_title: "Enrolled Faces",
    grp_enrolled_desc: "Each face stores irreversible 512-bit BioHash anchors sealed in TPM 2.0.",
    face_primary_title: "Primary Face (Face 1)",
    face_alt_prefix: "Alternate Appearance (Face",
    face_angles_unit: "pose prototypes",
    adaptive_bank_title: "Adaptive Learning Bank",
    adaptive_samples_unit: "adapted samples",
    btn_reset_adaptive: "Reset",
    enrolled_at_prefix: "Enrolled",
    dual_sensor_tag: "IR + RGB Dual Anchor",
    single_sensor_tag: "Single-Sensor Anchor",
    btn_delete: "Delete",
    empty_faces_title: "No Enrolled Faces Yet",
    empty_faces_sub: "Click 'Enroll New Face' above to register your face.",
    row_revoke_title: "Revoke All BioHash Templates",
    row_revoke_sub: "Permanently shred &amp; delete all TPM-sealed templates for current user",
    btn_revoke: "Revoke All",

    grp_history_title: "Recent Unlock History &amp; Scores",
    grp_history_desc: "Records every unlock attempt with IR/RGB BioHash score, Eye Aspect Ratio (EAR), and liveness probability.",
    row_clear_hist_title: "Clear Unlock History",
    row_clear_hist_sub: "Remove all logged unlock events from /var/lib/faceid-rs/history.jsonl",
    btn_clear_hist: "Clear History",
    empty_hist_title: "No Unlock Records Yet",
    empty_hist_sub: "Lock your screen or click 'Test Live Unlock' to record scores here.",
    hist_ok: "Unlocked",
    hist_fail: "Denied",
    hist_learned: "Learned",
    mode_5layer: "5-Layer NPU IR+RGB",
    mode_dark_ir: "Dark-Room Active IR",
    mode_ir_only: "IR Only",
    mode_rgb_only: "RGB Only",
    mode_nomatch: "No Match",

    grp_pref_title: "Preferences &amp; Security Policy",
    row_lang_title: "Interface Language",
    row_lang_sub: "Saved to ~/.config/faceid-panel/lang (reopen window to apply)",
    btn_save_lang: "Apply",
    toast_lang_saved: "Language saved — reopen Face ID panel to apply",
    row_thresh_title: "Active Security Thresholds",
    row_restart_title: "Restart Face ID Daemon",
    row_restart_sub: "Reload NPU models and systemd socket listener",
    btn_restart: "Restart",

    grp_models_title: "Model Candidates &amp; Downloader",
    grp_models_desc: "Select models for each stage. Missing ONNX files download automatically.",
    row_model_status_title: "Selected Models Status",
    row_det_title: "Face Detector (SCRFD)",
    row_det_sub: "Locates face bounding box &amp; 5 keypoints",
    row_rec_title: "Identity Recognizer (ArcFace 512D)",
    row_rec_sub: "Switching recognizer backbone requires re-enrolling your face",
    row_att_title: "Attention-Aware Gate (106-pt)",
    row_att_sub: "Blocks unlock when eyes are closed or looking away",
    row_liv_title: "RGB Anti-Spoofing (MiniFASNetV2)",
    row_liv_sub: "Rejects screens, photos, and mask seams on RGB frames",
    row_apply_title: "Save Selection &amp; Download Missing",
    row_apply_sub: "Downloads missing models, writes config.toml, and reloads daemon",
    btn_apply_models: "Apply & Download",
    row_list_models_title: "Inspect Local Models",
    row_list_models_sub: "Show installed models and sizes in /usr/local/share/faceid-models",
    btn_list_models: "List Models",
    row_detect_title: "Hardware Detection",
    row_detect_sub: "Probe IR/RGB cameras, Intel NPU, and TPM 2.0",
    btn_detect: "Detect",

    models_ready_fmt: "All selected models installed",
    models_missing_fmt: "Missing",

    log_ready: "Ready.\n",

    act_enroll: "Enroll Face (IR + RGB)",
    act_test: "Live Security Test",
    act_probe: "Probe Sensors",
    act_detect: "Hardware Detection",
    act_apply_models: "Apply & Download Models",
    act_list_models: "List Installed Models",
    act_restart: "Restart Daemon",
    act_revoke: "Revoke All Templates",
    act_delete_face: "Delete Face Template",
    act_clear_hist: "Clear Unlock History",
    toast_ok_suffix: "succeeded",
    toast_fail_suffix: "failed or cancelled",
    toast_launch_err: "launch error",
};

const ZH_HANS: Strings = Strings {
    app_title: "面容识别",
    refresh_tooltip: "刷新",
    tab_faces: "面容管理",
    tab_history: "解锁记录",
    tab_settings: "模型与设置",

    grp_status_title: "安全状态总览",
    row_daemon_title: "认证守护进程",
    row_npu_title: "Intel NPU 五层引擎",
    row_vault_title: "TPM 2.0 生物保险库",
    checking: "检测中...",

    npu_active: "已启用 — ResNet50 ArcFace + 2d106det 注视感知 + MiniFASNetV2 活体",
    npu_no_models: "已检测到 Intel NPU — 尚未安装可选五层 ONNX 模型",
    npu_cpu_fallback: "CPU 回退模式 — SCRFD + MobileFaceNet ArcFace",
    daemon_fmt_service: "服务",
    daemon_fmt_socket: "套接字",
    vault_tpm_sealed: "TPM 2.0 硬件密封",
    vault_host_key: "主机密钥",
    vault_user: "用户",
    vault_enrolled: "已录入",
    vault_not_enrolled: "未录入",

    grp_preview_title: "双摄实时预览与录入",
    grp_preview_desc: "左侧：RGB 彩色摄像头 · 右侧：850nm 红外摄像头（106 点黄色特征点实时覆盖）",
    preview_idle_hint: "点击「录入新面容」，缓慢转头直至信息采集达到 100%",
    preview_enrolling_hint: "正在开启双摄实时画面...",
    pose_front: "正视",
    pose_left: "左",
    pose_right: "右",
    pose_up: "上",
    pose_down: "下",
    pose_rotate_prefix: "缓慢转头覆盖",
    btn_enroll: "录入新面容",
    btn_test: "实时解锁测试",
    btn_probe: "传感器探针",

    grp_enrolled_title: "已录入面容",
    grp_enrolled_desc: "每条记录仅保存不可逆的 512-bit BioHash，由 TPM 2.0 硬件加密存储。",
    face_primary_title: "主面容（人脸 1）",
    face_alt_prefix: "备用外貌（人脸",
    face_angles_unit: "角度去噪原型",
    adaptive_bank_title: "自学习微调库",
    adaptive_samples_unit: "个自适应样本",
    btn_reset_adaptive: "重置",
    enrolled_at_prefix: "录入时间",
    dual_sensor_tag: "红外 + RGB 双摄锚点",
    single_sensor_tag: "单摄锚点",
    btn_delete: "删除",
    empty_faces_title: "尚未录入任何面容",
    empty_faces_sub: "点击上方「录入新面容」开始注册。",
    row_revoke_title: "吊销全部生物模板",
    row_revoke_sub: "永久粉碎并删除当前用户的全部 TPM 密封模板",
    btn_revoke: "全部吊销",

    grp_history_title: "最近解锁记录与打分",
    grp_history_desc: "记录每次解锁的红外/RGB BioHash 分数、睁眼度 (EAR)、活体分数与双摄同步延迟。",
    row_clear_hist_title: "清空解锁记录",
    row_clear_hist_sub: "清空 /var/lib/faceid-rs/history.jsonl 中的全部历史记录",
    btn_clear_hist: "清空记录",
    empty_hist_title: "暂无解锁记录",
    empty_hist_sub: "锁屏解锁或点击「实时解锁测试」后，打分记录会自动出现在这里。",
    hist_ok: "解锁成功",
    hist_fail: "未通过",
    hist_learned: "已自学习",
    mode_5layer: "五层 NPU 红外+RGB",
    mode_dark_ir: "暗光主动红外",
    mode_ir_only: "仅红外",
    mode_rgb_only: "仅 RGB",
    mode_nomatch: "未匹配",

    grp_pref_title: "偏好与安全策略",
    row_lang_title: "界面语言",
    row_lang_sub: "保存至 ~/.config/faceid-panel/lang（重新打开窗口后生效）",
    btn_save_lang: "保存",
    toast_lang_saved: "语言设置已保存，重新打开面容管理窗口即可生效",
    row_thresh_title: "当前安全阈值",
    row_restart_title: "重启面容守护进程",
    row_restart_sub: "重新加载 NPU 模型与 systemd 套接字监听",
    btn_restart: "重启服务",

    grp_models_title: "模型候选切换与下载",
    grp_models_desc: "为每个阶段选择候选模型，缺失的 ONNX 文件将自动下载。",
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
    row_list_models_sub: "检查 /usr/local/share/faceid-models 中的模型状态与体积",
    btn_list_models: "查看模型",
    row_detect_title: "探测硬件环境",
    row_detect_sub: "检查红外 / RGB 摄像头、Intel NPU 与 TPM 2.0",
    btn_detect: "探测硬件",

    models_ready_fmt: "所选模型已全部就绪",
    models_missing_fmt: "缺少模型",

    log_ready: "就绪。\n",

    act_enroll: "录入面容（红外 + RGB）",
    act_test: "实时解锁测试",
    act_probe: "传感器探针",
    act_detect: "硬件探测",
    act_apply_models: "应用并下载模型",
    act_list_models: "查看本地模型",
    act_restart: "重启守护进程",
    act_revoke: "吊销全部模板",
    act_delete_face: "删除面容模板",
    act_clear_hist: "清空解锁记录",
    toast_ok_suffix: "已完成",
    toast_fail_suffix: "失败或已取消",
    toast_launch_err: "启动失败",
};

const ZH_HANT: Strings = Strings {
    app_title: "面容辨識",
    refresh_tooltip: "重新整理",
    tab_faces: "面容管理",
    tab_history: "解鎖記錄",
    tab_settings: "模型與設定",

    grp_status_title: "安全狀態總覽",
    row_daemon_title: "認證守護程序",
    row_npu_title: "Intel NPU 五層引擎",
    row_vault_title: "TPM 2.0 生物保險庫",
    checking: "偵測中...",

    npu_active: "已啟用 — ResNet50 ArcFace + 2d106det 注視感知 + MiniFASNetV2 活體",
    npu_no_models: "已偵測到 Intel NPU — 尚未安裝可選五層 ONNX 模型",
    npu_cpu_fallback: "CPU 回退模式 — SCRFD + MobileFaceNet ArcFace",
    daemon_fmt_service: "服務",
    daemon_fmt_socket: "通訊端",
    vault_tpm_sealed: "TPM 2.0 硬體密封",
    vault_host_key: "主機金鑰",
    vault_user: "使用者",
    vault_enrolled: "已登錄",
    vault_not_enrolled: "未登錄",

    grp_preview_title: "雙攝即時預覽與登錄",
    grp_preview_desc: "左側：RGB 彩色攝影機 · 右側：850nm 紅外攝影機（106 點黃色特徵點即時覆蓋）",
    preview_idle_hint: "點選「登錄新面容」，緩慢轉頭直至資訊採集達到 100%",
    preview_enrolling_hint: "正在開啟雙攝即時畫面...",
    pose_front: "正視",
    pose_left: "左",
    pose_right: "右",
    pose_up: "上",
    pose_down: "下",
    pose_rotate_prefix: "緩慢轉頭覆蓋",
    btn_enroll: "登錄新面容",
    btn_test: "即時解鎖測試",
    btn_probe: "感測器探針",

    grp_enrolled_title: "已登錄面容",
    grp_enrolled_desc: "每筆記錄僅儲存不可逆的 512-bit BioHash，由 TPM 2.0 硬體加密。",
    face_primary_title: "主面容（人臉 1）",
    face_alt_prefix: "備用外貌（人臉",
    face_angles_unit: "角度去噪原型",
    adaptive_bank_title: "自學習微調庫",
    adaptive_samples_unit: "個自適應樣本",
    btn_reset_adaptive: "重設",
    enrolled_at_prefix: "登錄時間",
    dual_sensor_tag: "紅外 + RGB 雙攝錨點",
    single_sensor_tag: "單攝錨點",
    btn_delete: "刪除",
    empty_faces_title: "尚未登錄任何面容",
    empty_faces_sub: "點選上方「登錄新面容」開始註冊。",
    row_revoke_title: "撤銷全部生物範本",
    row_revoke_sub: "永久粉碎並刪除目前使用者的全部 TPM 密封範本",
    btn_revoke: "全部撤銷",

    grp_history_title: "最近解鎖記錄與評分",
    grp_history_desc: "記錄每次解鎖的紅外/RGB BioHash 分數、睜眼度 (EAR)、活體分數與同步延遲。",
    row_clear_hist_title: "清空解鎖記錄",
    row_clear_hist_sub: "清空 /var/lib/faceid-rs/history.jsonl 中的全部歷史記錄",
    btn_clear_hist: "清空記錄",
    empty_hist_title: "暫無解鎖記錄",
    empty_hist_sub: "鎖屏解鎖或點選「即時解鎖測試」後，評分記錄會自動顯示於此。",
    hist_ok: "解鎖成功",
    hist_fail: "未通過",
    hist_learned: "已自學習",
    mode_5layer: "五層 NPU 紅外+RGB",
    mode_dark_ir: "暗光主動紅外",
    mode_ir_only: "僅紅外",
    mode_rgb_only: "僅 RGB",
    mode_nomatch: "未匹配",

    grp_pref_title: "偏好與安全策略",
    row_lang_title: "介面語言",
    row_lang_sub: "儲存至 ~/.config/faceid-panel/lang（重新開啟視窗後生效）",
    btn_save_lang: "儲存",
    toast_lang_saved: "語言設定已儲存，重新開啟面容管理視窗即可生效",
    row_thresh_title: "目前安全閾值",
    row_restart_title: "重新啟動面容守護程序",
    row_restart_sub: "重新載入 NPU 模型與 systemd 通訊端監聽",
    btn_restart: "重新啟動",

    grp_models_title: "模型候選切換與下載",
    grp_models_desc: "為每個階段選擇候選模型，缺少的 ONNX 檔案會自動下載。",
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
    row_list_models_sub: "檢查 /usr/local/share/faceid-models 中的模型狀態與大小",
    btn_list_models: "檢視模型",
    row_detect_title: "偵測硬體環境",
    row_detect_sub: "檢查紅外 / RGB 攝影機、Intel NPU 與 TPM 2.0",
    btn_detect: "偵測硬體",

    models_ready_fmt: "所選模型已全部就緒",
    models_missing_fmt: "缺少模型",

    log_ready: "就緒。\n",

    act_enroll: "登錄面容（紅外 + RGB）",
    act_test: "即時解鎖測試",
    act_probe: "感測器探針",
    act_detect: "硬體偵測",
    act_apply_models: "套用並下載模型",
    act_list_models: "檢視本機模型",
    act_restart: "重新啟動守護程序",
    act_revoke: "撤銷全部範本",
    act_delete_face: "刪除面容範本",
    act_clear_hist: "清空解鎖記錄",
    toast_ok_suffix: "已完成",
    toast_fail_suffix: "失敗或已取消",
    toast_launch_err: "啟動失敗",
};

pub fn lang_pref_path() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    if home.is_empty() {
        return None;
    }
    Some(PathBuf::from(home).join(".config/faceid-panel/lang"))
}

pub fn read_saved_lang_pref() -> String {
    lang_pref_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "auto".to_string())
}

pub fn save_lang_pref(code: &str) -> Result<(), String> {
    let path = lang_pref_path().ok_or("HOME not set")?;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&path, format!("{code}\n")).map_err(|e| format!("write failed: {e}"))
}

fn parse_lang_code(raw: &str) -> Lang {
    let s = raw.trim().to_ascii_lowercase();
    if s.starts_with("zh_tw")
        || s.starts_with("zh-tw")
        || s.starts_with("zh_hk")
        || s.starts_with("zh-hk")
        || s.starts_with("zh_mo")
        || s.contains("hant")
    {
        Lang::ZhHant
    } else if s.starts_with("zh") {
        Lang::ZhHans
    } else {
        Lang::En
    }
}

pub fn detect_lang() -> Lang {
    let pref = read_saved_lang_pref();
    if pref != "auto" {
        return parse_lang_code(&pref);
    }
    for var in ["FACEID_LANG", "LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && trimmed != "C" && trimmed != "POSIX" {
                return parse_lang_code(trimmed);
            }
        }
    }
    Lang::En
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

    #[test]
    fn parses_chinese_locales() {
        assert_eq!(parse_lang_code("zh_CN.UTF-8"), Lang::ZhHans);
        assert_eq!(parse_lang_code("zh_CN:en_US"), Lang::ZhHans);
        assert_eq!(parse_lang_code("zh_TW.UTF-8"), Lang::ZhHant);
        assert_eq!(parse_lang_code("en_US.UTF-8"), Lang::En);
    }
}

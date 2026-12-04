use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NormalizedRegion {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EnterPublicationRequest {
    pub(crate) artwork_id: String,
    pub(crate) branch_id: String,
    pub(crate) artifact_path: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CertificationConfig {
    pub(crate) branch_id: String,
    pub(crate) title: String,
    pub(crate) creator: String,
    pub(crate) rights_statement: String,
    pub(crate) authentication_content: String,
    pub(crate) trustmark_enabled: bool,
    pub(crate) certificate_path: String,
    pub(crate) signing_algorithm: String,
    pub(crate) timestamp_url: Option<String>,
    pub(crate) jpeg_quality: u8,
    pub(crate) background_color: String,
    pub(crate) watermark_strength: f32,
    pub(crate) additional_regions: Vec<NormalizedRegion>,
    pub(crate) updated_ms: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PublishBranchRequest {
    pub(crate) artwork_id: String,
    pub(crate) branch_id: String,
    pub(crate) output_path: String,
    pub(crate) private_key_pem: String,
    pub(crate) config: CertificationConfig,
    pub(crate) watermark_id: Option<String>,
    pub(crate) preview_cache_token: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PublicationPreviewRequest {
    pub(crate) artwork_id: String,
    pub(crate) branch_id: String,
    pub(crate) config: CertificationConfig,
    pub(crate) watermark_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExportCertificationRecordRequest {
    pub(crate) artwork_id: String,
    pub(crate) record_id: String,
    pub(crate) output_path: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DecodeRequest {
    pub(crate) input_path: String,
    pub(crate) region: Option<NormalizedRegion>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PreviewImage {
    pub(crate) data_url: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) source_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PublicationPreview {
    pub(crate) branch_id: String,
    pub(crate) image: PreviewImage,
    pub(crate) original_image: PreviewImage,
    pub(crate) source_width: u32,
    pub(crate) source_height: u32,
    pub(crate) output_bytes: u64,
    pub(crate) watermark_id: Option<String>,
    pub(crate) cache_token: String,
    pub(crate) cache_hit: bool,
    pub(crate) render_ms: u64,
    pub(crate) encode_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EstimateRequest {
    pub(crate) artwork_id: String,
    pub(crate) branch_id: String,
    pub(crate) jpeg_quality: u8,
    pub(crate) background_color: String,
}

/// 高清局部的像素来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PreviewTileSource {
    /// 缓存的无签名 JPEG（导出图预览）。
    Compressed,
    /// 分支的仓库最终成品（原始成品对比）。
    Original,
    /// 外部图片（识别页待识别图片的框选放大镜）。
    External,
}

/// 高清局部请求：在源分辨率坐标系内裁剪一块区域。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PreviewTileRequest {
    pub(crate) source: PreviewTileSource,
    #[serde(default)]
    pub(crate) cache_token: Option<String>,
    /// 作品级源（压缩/原始成品）所属作品；外部源不需要。
    #[serde(default)]
    pub(crate) artwork_id: Option<String>,
    #[serde(default)]
    pub(crate) branch_id: Option<String>,
    /// 外部源的绝对路径；仅 `External` 使用，且必须已由文件选择器或拖放导入授权。
    #[serde(default)]
    pub(crate) path: Option<String>,
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) max_edge: u32,
}

/// 拖放导入的待识别图片：前端读取的原始字节（Base64 编码）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StageImportRequest {
    pub(crate) file_name: String,
    pub(crate) data_base64: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileSizeEstimate {
    pub(crate) jpeg_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ValidationItem {
    pub(crate) code: String,
    pub(crate) explanation: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CertificationRecord {
    pub(crate) id: String,
    pub(crate) artwork_id: String,
    pub(crate) artwork_title: String,
    pub(crate) branch_id: String,
    pub(crate) branch_title: String,
    pub(crate) history_id: String,
    pub(crate) watermark_id: Option<String>,
    pub(crate) trustmark_enabled: bool,
    pub(crate) output_path: String,
    pub(crate) output_sha256: String,
    pub(crate) output_bytes: u64,
    pub(crate) title: String,
    pub(crate) creator: String,
    pub(crate) rights_statement: String,
    pub(crate) authentication_content: String,
    pub(crate) additional_regions: Vec<NormalizedRegion>,
    pub(crate) c2pa_manifest_label: Option<String>,
    pub(crate) c2pa_manifest_json: Option<String>,
    pub(crate) validation_state: Option<String>,
    pub(crate) created_ms: i64,
}

/// 根库 `certification_index` 的搜索结果：只含投影字段，完整记录命中后再回
/// 所属作品库取。字段与识别页列表展示一致，不复制 C2PA manifest 或区域。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CertificationRecordSummary {
    pub(crate) id: String,
    pub(crate) artwork_id: String,
    pub(crate) artwork_title: String,
    /// 所属作品当前在回收站。搜索结果照旧返回这些记录，只在界面上标注，
    /// 不把它们从可搜范围里剔除。
    pub(crate) artwork_trashed: bool,
    pub(crate) branch_id: String,
    pub(crate) branch_title: String,
    pub(crate) watermark_id: Option<String>,
    pub(crate) trustmark_enabled: bool,
    pub(crate) output_path: String,
    pub(crate) output_bytes: u64,
    pub(crate) title: String,
    pub(crate) creator: String,
    pub(crate) created_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FinalArtifact {
    pub(crate) id: String,
    pub(crate) branch_id: String,
    pub(crate) history_id: String,
    pub(crate) source_path: String,
    pub(crate) source_sha256: String,
    pub(crate) media_type: String,
    pub(crate) byte_size: u64,
    pub(crate) created_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BranchPublication {
    pub(crate) branch_id: String,
    pub(crate) artifact: Option<FinalArtifact>,
    pub(crate) config: CertificationConfig,
    pub(crate) records: Vec<CertificationRecord>,
    pub(crate) models_ready: bool,
    pub(crate) model_variant: String,
    pub(crate) encoder_sha256: Option<String>,
    pub(crate) decoder_sha256: Option<String>,
}

/// 小选区水印警告的稳定边长阈值（像素）。
///
/// 实测最小稳定边长为 256（见 `docs/user/stress-test-report.md` 的「认证（G 组）」）：
/// 选区在 rendition 上的任一边长小于该值时，像素域水印回读不保证，发布时给出提示。
pub(crate) const WATERMARK_MIN_STABLE_EDGE: u32 = 256;

/// 一条小选区水印警告：某个水印选区在 rendition 上的像素边长小于阈值。
///
/// 判定用的是**送进编码器的那张 rendition** 的像素尺寸，不是界面预览的显示分辨率。
/// 这是提示不是错误——发布照常成功。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WatermarkSizeWarning {
    pub(crate) region_index: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) threshold: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PublishResult {
    pub(crate) record: CertificationRecord,
    pub(crate) watermark_warnings: Vec<WatermarkSizeWarning>,
    pub(crate) rendition_cache_hit: bool,
    pub(crate) render_ms: u64,
    pub(crate) encode_ms: u64,
    pub(crate) signing_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DecodeResult {
    pub(crate) watermark_present: bool,
    pub(crate) watermark_id: Option<String>,
    pub(crate) c2pa_present: bool,
    pub(crate) c2pa_validation_state: Option<String>,
    pub(crate) c2pa_validation_status: Vec<ValidationItem>,
    pub(crate) c2pa_record_id: Option<String>,
    pub(crate) c2pa_watermark_id: Option<String>,
    pub(crate) identifiers_match: Option<bool>,
    pub(crate) title: Option<String>,
    pub(crate) creator: Option<String>,
    pub(crate) rights_statement: Option<String>,
    pub(crate) authentication_content: Option<String>,
    pub(crate) manifest_json: Option<String>,
    pub(crate) matches: Vec<CertificationMatch>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CertificationMatch {
    pub(crate) record: CertificationRecord,
    /// 所属作品库可读且已取回完整记录；为假时 `record` 只有投影级字段，
    /// 界面提示详情不可用，不把它当作已验证的完整记录。
    pub(crate) details_available: bool,
    pub(crate) evidence_sources: Vec<String>,
}

/// 旧格式清单的验证状态值：能读、能按声明匹配，但签名与文件哈希都没有被验证。
pub(crate) const LEGACY_VALIDATION_STATE: &str = "LegacyUnverified";

pub(crate) struct ManifestSummary {
    pub(crate) present: bool,
    pub(crate) validation_accepted: bool,
    pub(crate) validation_state: Option<String>,
    pub(crate) validation_status: Vec<ValidationItem>,
    pub(crate) record_id: Option<String>,
    pub(crate) watermark_id: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) creator: Option<String>,
    pub(crate) rights_statement: Option<String>,
    pub(crate) authentication_content: Option<String>,
    pub(crate) manifest_json: Option<String>,
}

impl ManifestSummary {
    pub(crate) fn absent() -> Self {
        Self {
            present: false,
            validation_accepted: false,
            validation_state: None,
            validation_status: Vec::new(),
            record_id: None,
            watermark_id: None,
            title: None,
            creator: None,
            rights_statement: None,
            authentication_content: None,
            manifest_json: None,
        }
    }

    /// 由旧版（c2pa 0.90 及更早）清单的只读解析得到。
    pub(crate) fn legacy_format(&self) -> bool {
        self.validation_state.as_deref() == Some(LEGACY_VALIDATION_STATE)
    }
}

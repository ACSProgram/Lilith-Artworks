export interface NormalizedRegion {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface PreviewImage {
  dataUrl: string;
  width: number;
  height: number;
  sourceBytes: number;
}

export interface FileSizeEstimate {
  jpegBytes: number;
}

export interface CertificationConfig {
  branchId: string;
  title: string;
  creator: string;
  rightsStatement: string;
  authenticationContent: string;
  trustmarkEnabled: boolean;
  certificatePath: string;
  signingAlgorithm: string;
  timestampUrl: string | null;
  jpegQuality: number;
  backgroundColor: string;
  watermarkStrength: number;
  additionalRegions: NormalizedRegion[];
  updatedMs: number;
}

export interface FinalArtifact {
  id: string;
  branchId: string;
  historyId: string;
  sourcePath: string;
  sourceSha256: string;
  mediaType: string;
  byteSize: number;
  createdMs: number;
}

/** 根库 `certification_index` 的搜索结果：只有投影字段，完整记录命中后再取。 */
export interface CertificationRecordSummary {
  id: string;
  artworkId: string;
  artworkTitle: string;
  /**
   * 所属作品在回收站。只有搜索命中带这个字段：它来自根库 `library_nodes`，从作品库
   * 读出的完整记录（`CertificationRecord`）不带，因此是可选字段。
   */
  artworkTrashed?: boolean;
  branchId: string;
  branchTitle: string;
  watermarkId: string | null;
  trustmarkEnabled: boolean;
  outputPath: string;
  outputBytes: number;
  title: string;
  creator: string;
  createdMs: number;
}

export interface CertificationRecord extends CertificationRecordSummary {
  historyId: string;
  outputSha256: string;
  rightsStatement: string;
  authenticationContent: string;
  additionalRegions: NormalizedRegion[];
  c2paManifestLabel: string | null;
  c2paManifestJson: string | null;
  validationState: string | null;
}

export interface AuthenticityBranch {
  id: string;
  title: string;
  headHistoryId: string | null;
}

export interface BranchPublication {
  branchId: string;
  artifact: FinalArtifact | null;
  config: CertificationConfig;
  records: CertificationRecord[];
  modelsReady: boolean;
  modelVariant: string;
  encoderSha256: string | null;
  decoderSha256: string | null;
}

export interface PublishBranchRequest {
  artworkId: string;
  branchId: string;
  outputPath: string;
  privateKeyPem: string;
  config: CertificationConfig;
  watermarkId: string | null;
  previewCacheToken?: string | null;
}

export interface PublicationPreviewRequest {
  artworkId: string;
  branchId: string;
  config: CertificationConfig;
  watermarkId: string | null;
}

export type PreviewTileSource = "compressed" | "original" | "external";

/** 质量预览对话框可用的局部图来源：本次预览的缓存 JPEG 与分支最终成品。 */
export type OutputPreviewTileSource = Exclude<PreviewTileSource, "external">;

export interface PreviewTileRequest {
  source: PreviewTileSource;
  cacheToken: string | null;
  /** 作品级源（压缩/原始成品）所属作品；外部源不需要。 */
  artworkId?: string | null;
  branchId: string | null;
  /** 外部源（识别页待识别图片）的绝对路径；仅 `source === "external"` 时使用。 */
  path?: string | null;
  x: number;
  y: number;
  width: number;
  height: number;
  maxEdge: number;
}

export interface PublicationPreview {
  branchId: string;
  image: PreviewImage;
  originalImage: PreviewImage;
  sourceWidth: number;
  sourceHeight: number;
  outputBytes: number;
  watermarkId: string | null;
  cacheToken: string;
  cacheHit: boolean;
  renderMs: number;
  encodeMs: number;
}

export interface DroppedImageImport {
  fileName: string;
  dataBase64: string;
}

export interface WatermarkSizeWarning {
  regionIndex: number;
  width: number;
  height: number;
  threshold: number;
}

export interface PublishResult {
  record: CertificationRecord;
  watermarkWarnings: WatermarkSizeWarning[];
  renditionCacheHit: boolean;
  renderMs: number;
  encodeMs: number;
  signingMs: number;
}

export interface ValidationItem {
  code: string;
  explanation: string;
}

export interface DecodeResult {
  watermarkPresent: boolean;
  watermarkId: string | null;
  c2paPresent: boolean;
  c2paValidationState: string | null;
  c2paValidationStatus: ValidationItem[];
  c2paRecordId: string | null;
  c2paWatermarkId: string | null;
  identifiersMatch: boolean | null;
  title: string | null;
  creator: string | null;
  rightsStatement: string | null;
  authenticationContent: string | null;
  manifestJson: string | null;
  matches: CertificationMatch[];
}

export interface CertificationMatch {
  record: CertificationRecord;
  /** 所属作品库可读且详情已取回；为假时只有投影级字段。 */
  detailsAvailable: boolean;
  evidenceSources: Array<"c2pa" | "trustmark">;
}

/** 手动重建根库认证索引的结果：跳过的作品库不可读，其它作品照常重建。 */
export interface CertificationIndexRebuildReport {
  indexed: number;
  totalArtworks: number;
  skippedArtworks: string[];
}

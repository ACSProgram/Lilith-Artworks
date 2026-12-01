import { invokeCommand } from "../../shared/tauri";
import type { CleanupReport } from "../../shared/fileCleanup";
import type {
  BranchPublication,
  CertificationIndexRebuildReport,
  CertificationRecordSummary,
  DecodeResult,
  DroppedImageImport,
  FileSizeEstimate,
  NormalizedRegion,
  PreviewImage,
  PreviewTileRequest,
  PublicationPreview,
  PublicationPreviewRequest,
  PublishBranchRequest,
  PublishResult,
} from "./types";

export const authenticityApi = {
  getPublication: (artworkId: string, branchId: string) =>
    invokeCommand<BranchPublication>("get_branch_publication", { artworkId, branchId }),
  enterPublication: (artworkId: string, branchId: string, artifactPath: string) =>
    invokeCommand<BranchPublication>("enter_branch_publication", {
      request: { artworkId, branchId, artifactPath },
    }),
  publish: (request: PublishBranchRequest) =>
    invokeCommand<PublishResult>("publish_branch_artifact", { request }),
  previewPublication: (request: PublicationPreviewRequest) =>
    invokeCommand<PublicationPreview>("preview_branch_artifact_output", { request }),
  previewTile: (request: PreviewTileRequest) =>
    invokeCommand<PreviewImage>("preview_authenticity_tile", { request }),
  stageDroppedImage: (request: DroppedImageImport) =>
    invokeCommand<string>("stage_authenticity_input", { request }),
  deleteRecord: (artworkId: string, recordId: string) =>
    invokeCommand<CleanupReport>("delete_certification_record", { artworkId, recordId }),
  cancelOperation: () =>
    invokeCommand<boolean>("cancel_authenticity_operation"),
  cancelPublication: (artworkId: string, branchId: string) =>
    invokeCommand<CleanupReport>("cancel_branch_publication", { artworkId, branchId }),
  previewExternal: (path: string) =>
    invokeCommand<PreviewImage>("preview_authenticity_image", { path }),
  previewArtifact: (artworkId: string, branchId: string) =>
    invokeCommand<PreviewImage>("preview_branch_artifact", { artworkId, branchId }),
  previewRecord: (artworkId: string, recordId: string) =>
    invokeCommand<PreviewImage>("preview_certification_record", { artworkId, recordId }),
  exportRecord: (artworkId: string, recordId: string, outputPath: string) =>
    invokeCommand<void>("export_certification_record", {
      request: { artworkId, recordId, outputPath },
    }),
  estimate: (
    artworkId: string,
    branchId: string,
    jpegQuality: number,
    backgroundColor: string,
  ) => invokeCommand<FileSizeEstimate>("estimate_authenticity_output_size", {
    request: { artworkId, branchId, jpegQuality, backgroundColor },
  }),
  decode: (inputPath: string, region: NormalizedRegion | null) =>
    invokeCommand<DecodeResult>("decode_authenticity", {
      request: { inputPath, region },
    }),
  searchRecords: (query: string) =>
    invokeCommand<CertificationRecordSummary[]>("search_certification_records", { query }),
  rebuildCertificationIndex: () =>
    invokeCommand<CertificationIndexRebuildReport>("rebuild_certification_index"),
};

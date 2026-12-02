import { invokeCommand } from "../../shared/tauri";
import type { CleanupReport } from "../../shared/fileCleanup";
import type {
  CreateArtworkRequest,
  LibrarySearchResult,
  LibraryTrashEntry,
  LibraryTree,
  MoveLibraryNodesRequest,
  TrashExternalArtwork,
} from "./types";

export const libraryApi = {
  listTree: () => invokeCommand<LibraryTree>("list_library_tree"),
  search: (query: string) =>
    invokeCommand<LibrarySearchResult[]>("search_library", { query }),
  createGroup: (parentId: string | null, title: string) =>
    invokeCommand<LibraryTree>("create_library_group", { parentId, title }),
  createArtwork: (request: CreateArtworkRequest) =>
    invokeCommand<LibraryTree>("create_library_artwork", { request }),
  importArtwork: (parentId: string | null, directory: string) =>
    invokeCommand<LibraryTree>("import_library_artwork", { parentId, directory }),
  renameNode: (id: string, title: string) =>
    invokeCommand<LibraryTree>("rename_library_node", { id, title }),
  trashNodes: (ids: string[]) =>
    invokeCommand<LibraryTree>("trash_library_nodes", { ids }),
  listTrash: () => invokeCommand<LibraryTrashEntry[]>("list_library_trash"),
  listTrashExternalArtworks: () =>
    invokeCommand<TrashExternalArtwork[]>("list_library_trash_external_artworks"),
  restoreTrash: (id: string) =>
    invokeCommand<LibraryTree>("restore_library_trash", { id }),
  /** 永久删除：外置作品默认只移出库，`cleanDataArtworkIds` 里的才清理受管数据。 */
  permanentlyDeleteTrash: (ids: string[], cleanDataArtworkIds: string[] = []) =>
    invokeCommand<CleanupReport>("permanently_delete_library_trash", {
      ids,
      cleanDataArtworkIds,
    }),
  emptyTrash: (cleanDataArtworkIds: string[] = []) =>
    invokeCommand<CleanupReport>("empty_library_trash", { cleanDataArtworkIds }),
  moveNodes: (request: MoveLibraryNodesRequest) =>
    invokeCommand<LibraryTree>("move_library_nodes", { request }),
};

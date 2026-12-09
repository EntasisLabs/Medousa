/** Plain folders on the workshop's disk. See docs/engine/folders.md. */

import { daemonUnary, type OperationId } from "./contractClient";
import type {
  FolderBrowseResponse,
  FolderCreateRequest,
  FolderFileResponse,
  FolderIndexResponse,
  FolderMoveRequest,
  FolderPathResponse,
  FolderRoot,
  FolderRootsResponse,
  FolderSearchResponse,
  FolderTreeResponse,
  FolderWriteRequest,
  FolderWriteResponse,
} from "$lib/types/generated/daemon_api";

export class FolderRequestError extends Error {
  constructor(
    message: string,
    readonly status: number | null,
  ) {
    super(message);
  }
}

/** Transports report failures as text: `workshop returned HTTP 409 Conflict: {…}`. */
export function folderRequestError(cause: unknown): FolderRequestError {
  const raw = cause instanceof Error ? cause.message : String(cause);
  const status = raw.match(/HTTP\s+(\d{3})/i)?.[1];
  let message = raw;
  const start = raw.indexOf("{");
  if (start >= 0) {
    try {
      message = (JSON.parse(raw.slice(start)) as { message?: string }).message || raw;
    } catch {
      /* Not an error envelope. */
    }
  }
  return new FolderRequestError(message, status ? Number(status) : null);
}

async function call<T>(
  operation: OperationId,
  id?: string,
  query?: Record<string, string>,
  body?: unknown,
): Promise<T> {
  try {
    return await daemonUnary<T>(operation, id ? { id } : {}, body, null, query);
  } catch (cause) {
    throw folderRequestError(cause);
  }
}

export const listFolders = async () =>
  (await call<FolderRootsResponse>("folders.get")).roots;

export const registerFolder = (path: string) =>
  call<FolderRoot>("folders.post", undefined, undefined, { path, label: null });

export const forgetFolder = (id: string) => call<null>("folders.by_id.delete", id);

export const browseWorkshop = (path?: string) =>
  call<FolderBrowseResponse>("folders.browse.get", undefined, path ? { path } : undefined);

export const listFolderTree = (id: string, path: string) =>
  call<FolderTreeResponse>("folders.by_id.tree.get", id, path ? { path } : undefined);

export const indexFolder = (id: string) =>
  call<FolderIndexResponse>("folders.by_id.index.get", id);

export type FolderSearchOptions = { glob: string; matchCase: boolean; regex: boolean };

export const searchFolder = (id: string, q: string, options: FolderSearchOptions) =>
  call<FolderSearchResponse>("folders.by_id.search.get", id, {
    q,
    ...(options.glob.trim() ? { glob: options.glob.trim() } : {}),
    ...(options.matchCase ? { case: "true" } : {}),
    ...(options.regex ? { regex: "true" } : {}),
  });

export const readFolderFile = (id: string, path: string) =>
  call<FolderFileResponse>("folders.by_id.file.get", id, { path });

export const writeFolderFile = (id: string, request: FolderWriteRequest) =>
  call<FolderWriteResponse>("folders.by_id.file.put", id, undefined, request);

export const createFolderEntry = (id: string, request: FolderCreateRequest) =>
  call<FolderPathResponse>("folders.by_id.file.post", id, undefined, request);

export const moveFolderEntry = (id: string, request: FolderMoveRequest) =>
  call<FolderPathResponse>("folders.by_id.file.patch", id, undefined, request);

export const trashFolderEntry = (id: string, path: string, digest?: string | null) =>
  call<null>("folders.by_id.file.delete", id, {
    path,
    ...(digest ? { expected_digest: digest } : {}),
  });

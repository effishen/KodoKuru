// Uploading files into a workspace, shared by the file explorer and the
// chat box. Each file streams to disk on the server (no size limit there);
// progress comes from XMLHttpRequest, which fetch() can't report.

/** `ref:<name>`: the files of a referenced workspace (read-only). */
export type Root = "files" | "inputs" | `ref:${string}`;

export interface UploadItem {
  /** Path inside the root, e.g. "data/run 1.csv". */
  path: string;
  file: File;
}

export interface UploadProgress {
  path: string;
  loaded: number;
  total: number;
  state: "uploading" | "done" | "error" | "exists";
  mtime?: number;
  error?: string;
}

/** Upload one file; resolves with the final state (never rejects). */
export function uploadOne(
  wsId: string,
  root: Root,
  item: UploadItem,
  overwrite: boolean,
  onProgress: (p: UploadProgress) => void,
): Promise<UploadProgress> {
  return new Promise((resolve) => {
    const xhr = new XMLHttpRequest();
    const q = new URLSearchParams({ root, path: item.path });
    if (overwrite) q.set("overwrite", "true");
    xhr.open("PUT", `/api/workspaces/${wsId}/files/content?${q}`);
    xhr.setRequestHeader("X-KodoKuru", "1");
    xhr.setRequestHeader("Content-Type", "application/octet-stream");
    const base = { path: item.path, total: item.file.size };
    xhr.upload.onprogress = (e) =>
      onProgress({ ...base, loaded: e.loaded, state: "uploading" });
    xhr.onload = () => {
      let msg = "";
      let mtime: number | undefined;
      try {
        const result = JSON.parse(xhr.responseText);
        msg = result?.error ?? "";
        mtime = result?.mtime;
      } catch {
        msg = xhr.responseText;
      }
      const p: UploadProgress =
        xhr.status >= 200 && xhr.status < 300
          ? { ...base, loaded: base.total, state: "done", mtime }
          : xhr.status === 409 && !overwrite && msg.includes("file")
            ? { ...base, loaded: 0, state: "exists", error: msg }
            : {
                ...base,
                loaded: 0,
                state: "error",
                error: msg || `HTTP ${xhr.status}`,
              };
      if (xhr.status === 401)
        window.dispatchEvent(new Event("kk-unauthorized"));
      onProgress(p);
      resolve(p);
    };
    xhr.onerror = () => {
      const p: UploadProgress = {
        ...base,
        loaded: 0,
        state: "error",
        error: "connection lost",
      };
      onProgress(p);
      resolve(p);
    };
    onProgress({ ...base, loaded: 0, state: "uploading" });
    xhr.send(item.file);
  });
}

/** Files from a drop, including the contents of dropped folders, with their
 *  paths relative to the drop. */
export async function filesFromDrop(dt: DataTransfer): Promise<UploadItem[]> {
  const entries = Array.from(dt.items ?? [])
    .map((i) => (i.kind === "file" ? i.webkitGetAsEntry?.() : null))
    .filter((e): e is FileSystemEntry => !!e);
  if (!entries.length)
    return Array.from(dt.files).map((f) => ({ path: f.name, file: f }));
  const out: UploadItem[] = [];
  const walk = async (e: FileSystemEntry, prefix: string): Promise<void> => {
    if (e.isFile) {
      const f = await new Promise<File>((res, rej) =>
        (e as FileSystemFileEntry).file(res, rej),
      );
      out.push({ path: prefix + e.name, file: f });
    } else if (e.isDirectory) {
      const reader = (e as FileSystemDirectoryEntry).createReader();
      // readEntries returns at most ~100 entries per call.
      for (;;) {
        const batch = await new Promise<FileSystemEntry[]>((res, rej) =>
          reader.readEntries(res, rej),
        );
        if (!batch.length) break;
        for (const c of batch) await walk(c, `${prefix}${e.name}/`);
      }
    }
  };
  for (const e of entries) await walk(e, "");
  return out;
}

export function fmtSize(n: number) {
  if (n >= 1 << 30) return `${(n / (1 << 30)).toFixed(1)} GB`;
  if (n >= 1 << 20) return `${(n / (1 << 20)).toFixed(1)} MB`;
  if (n >= 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${n} B`;
}

/** Whether a drag carries files (not text or a link). */
export const dragHasFiles = (e: React.DragEvent) =>
  Array.from(e.dataTransfer.types).includes("Files");
